//! The agent can publish a checked intent; only the operator can turn a pending intent into a dispatch.
use super::*;
use wire::{Nonce, ReviewResult};
use std::os::fd::AsRawFd;

struct Candidate {
    base: Base,
    checked: VerifyResult,
    binary: PathBuf,
    _bundle: Bundle,
}

struct Candidate3 {
    base: Base,
    checked: VerifyResult,
    native: fs::File,
    artifact: Artifact,
    _reservation: Reservation,
}

fn published(host: &mut ManagedHost, result: io::Result<Publication>, id: &Hash, slot: &str) -> Result<Publication, RpcError> {
    result.map_err(|e| {
        if host.ledger().is_uncertain() {
            eprintln!("agentlangd: proposal {id} needs exclusive recovery: {e}");
            host.interrupt_dispatch();
            return rpc("E_TRANSPORT", "proposal publication is not confirmed; query this proposal after recovery",
                details(json!({"status": host.status(), "reason": "control_ledger_uncertain", "proposal_id": id})));
        }
        if e.kind() == io::ErrorKind::WouldBlock { return busy(ServiceStatus::Ready, slot); }
        if e.kind() == io::ErrorKind::OutOfMemory {
            return transfer_error(TransferError::limit("memory", host.ledger().index_budget()));
        }
        eprintln!("agentlangd: cannot publish proposal {id}: {e}");
        rpc("E_STORE_WRITE", "the proposal record could not be written; nothing was dispatched",
            details(json!({"reason": "control_ledger", "proposal_id": id})))
    })
}

fn receipt(publication: Publication) -> Receipt {
    match publication { Publication::Recorded(r) | Publication::Existing(r) => r }
}

impl Daemon {
    fn candidate(&self, commit: u64, hash: &Hash, source: impl Into<String>) -> Result<Candidate, RpcError> {
        let (base, job) = self.patch_job(commit, hash, source)?;
        let bundle = Bundle(self.bundle_path());
        let built = self.build(&job, Some(&bundle.0)).map_err(|(_, e)| e)?;
        let checked = facts(&built)?;
        let binary = bundle_binary(&bundle.0).map_err(|e| rpc("E_CC_FAILED",
            format!("the verified bundle is unusable: {e}"), details(json!({"reason": "isolation_unavailable"}))))?;
        Ok(Candidate { base, checked, binary, _bundle: bundle })
    }

    fn recheck(host: &mut ManagedHost, base: &Base) -> Result<(), RpcError> {
        let live = Self::base(host)?;
        Self::stale(&live, base.commit_id, &base.ir_hash)?;
        if live.grants != base.grants {
            return Err(rpc("E_PATCH_STALE_BASE", "the cell's grants changed since the proposal was checked",
                details(json!({"base_commit": base.commit_id, "commit_id": live.commit_id}))));
        }
        Ok(())
    }

    fn after_publication(&self, host: &mut ManagedHost, publication: Publication, c: Candidate) -> Result<Receipt, RpcError> {
        match publication {
            Publication::Recorded(Receipt::Dispatching { proposal_id }) =>
                self.dispatch(host, &proposal_id, c.base, c.checked, |host, note, base, checked| {
                    Ok(host.patch(&c.binary, &checked.ir_hash, &base.ir_hash, note, &checked.added_caps)?
                        .map(|r| (r.new_gen, None)))
                }),
            other => Ok(receipt(other)),
        }
    }

    pub(super) fn submit(&self, p: &SubmitParams) -> Result<Receipt, RpcError> {
        let id = p.proposal_id(&self.cell);
        {
            let mut guard = self.lock();
            let host = guard.as_mut().ok_or_else(|| busy(ServiceStatus::Recovering, "shutting_down"))?;
            if let Some(r) = Self::existing(host, &id)? { return Ok(r); }
        }
        let c = self.candidate(p.base_commit, &p.base_ir_hash, &p.source)?;
        let mut guard = self.lock();
        let host = guard.as_mut().ok_or_else(|| busy(ServiceStatus::Recovering, "shutting_down"))?;
        if let Some(r) = Self::existing(host, &id)? { return Ok(r); }
        Self::recheck(host, &c.base)?;
        let slot = if c.checked.added_caps.is_empty() { "dispatch_unresolved" } else { "approval_pending" };
        let result = host.ledger().submit(p, c.checked.clone());
        let publication = published(host, result, &id, slot)?;
        self.after_publication(host, publication, c)
    }

    pub(super) fn approve(&self, id: &Hash, review: ReviewResult) -> Result<Receipt, RpcError> {
        // Rebuild only from the source object verified by the ledger, never from operator input.
        let candidate = self.candidate(review.base_commit, &review.base_ir_hash, review.source);
        let mut guard = self.lock();
        let host = guard.as_mut().ok_or_else(|| busy(ServiceStatus::Recovering, "shutting_down"))?;
        let current = host.ledger().proposal(id).map_err(ledger_error)?;
        if !matches!(current, Receipt::Pending { .. }) { return Ok(current.clone()); }
        let candidate = candidate.and_then(|c| {
            Self::recheck(host, &c.base)?;
            if c.checked.ir_hash != review.candidate_ir_hash || c.checked.added_caps != review.added_caps {
                return Err(rpc("E_PATCH_STALE_BASE", "the candidate or capability delta no longer matches the reviewed proposal",
                    details(json!({"proposal_id": id}))));
            }
            Ok(c)
        });
        let c = match candidate {
            Ok(c) => c,
            Err(e) if e.code == "E_CELL_BUSY" => return Err(e), // transient host loss is not a decision
            Err(e) => {
                let result = host.ledger().reject_recheck(id, e);
                return published(host, result, id, "dispatch_unresolved").map(receipt);
            }
        };
        let result = host.ledger().approve(id);
        let publication = published(host, result, id, "dispatch_unresolved")?;
        self.after_publication(host, publication, c)
    }

    fn build_patch3(&self, commit: u64, hash: &Hash, patch: (&fs::File, &Artifact), build: bool)
        -> Result<(Base, BuiltWire3), RpcError>
    {
        let (base, _reservation, file, artifact) = self.patch_base3(commit, hash)?;
        let input = JobInput::Patch { base: (&file, &artifact), base_commit: commit, base_ir_hash: hash, patch };
        let built = self.build3(input, &base.grants, build.then_some(self.builds.as_path())).map_err(|(_, e)| e)?;
        if built.checked.cell != self.cell {
            return Err(RpcError::with_reason("E_CC_FAILED", "the worker returned a different cell", "isolation_unavailable"));
        }
        Ok((base, built))
    }

    pub(super) fn verify3(&self, commit: u64, hash: &Hash, patch: (&fs::File, &Artifact)) -> Result<VerifyResult, RpcError> {
        let (_, built) = self.build_patch3(commit, hash, patch, false)?;
        Ok(VerifyResult { ir_hash: built.checked.ir_hash, added_caps: built.checked.added_caps })
    }

    fn candidate3(&self, commit: u64, hash: &Hash, patch: (&fs::File, &Artifact)) -> Result<Candidate3, RpcError> {
        // A worker can return at most its scratch budget of native bytes.
        let reservation = self.transfers.admit(self.profile.limits.scratch).map_err(transfer_error)?;
        let (base, built) = self.build_patch3(commit, hash, patch, true)?;
        let (native, artifact) = built.native.ok_or_else(|| {
            RpcError::with_reason("E_CC_FAILED", "the worker returned no native candidate", "isolation_unavailable")
        })?;
        let checked = VerifyResult { ir_hash: built.checked.ir_hash, added_caps: built.checked.added_caps };
        Ok(Candidate3 { base, checked, native, artifact, _reservation: reservation })
    }

    fn prepare3(&self, host: &mut ManagedHost, candidate: &Candidate3) -> Result<(TransferId, fs::File), RpcError> {
        let records = host.reserve_patch_records().map_err(|e| transfer_error(TransferError::store(&e)))?;
        let code = host.prepare_code(&candidate.native, &candidate.artifact)
            .map_err(|e| Self::host_unavailable(host, &e))?.map_err(|e| self.scrub(e))?;
        Ok((code, records))
    }

    fn complete3(&self, host: &mut ManagedHost, id: &Hash, prepared: (TransferId, fs::File), candidate: Candidate3,
        publication: Result<Publication, RpcError>,
    ) -> Result<Receipt, RpcError> {
        let (code, records) = prepared;
        drop(records);
        let result = match publication {
            Ok(Publication::Recorded(Receipt::Dispatching { .. })) =>
                self.dispatch(host, id, candidate.base, candidate.checked, |host, _, base, checked| {
                    Ok(host.patch_prepared(&code, id, base.commit_id, &base.ir_hash, &checked.ir_hash, &checked.added_caps)?
                        .map(|r| (r.new_gen, Some(r.commit_id))))
                }),
            other => other.map(receipt),
        };
        if host.status() == ServiceStatus::Ready && let Err(e) = host.transfer_close(&code) {
            let _ = Self::host_unavailable(host, &e);
        }
        result
    }

    pub(super) fn submit3(&self, commit: u64, hash: &Hash, nonce: &Nonce, patch: (&fs::File, &Artifact))
        -> Result<Receipt, RpcError>
    {
        // Open a separate read offset even if the same sealed transfer is reused.
        let reader = fs::File::open(format!("/proc/self/fd/{}", patch.0.as_raw_fd()))
            .map_err(|e| transfer_error(TransferError::store(&e)))?;
        let id = wire::proposal_id(&self.cell, commit, hash, nonce, reader)
            .map_err(|e| transfer_error(TransferError::store(&e)))?;
        {
            let mut guard = self.lock();
            let host = guard.as_mut().ok_or_else(|| busy(ServiceStatus::Recovering, "shutting_down"))?;
            if let Some(r) = Self::existing(host, &id)? { return Ok(r); }
        }
        let candidate = self.candidate3(commit, hash, patch)?;
        let mut guard = self.lock();
        let host = guard.as_mut().ok_or_else(|| busy(ServiceStatus::Recovering, "shutting_down"))?;
        if let Some(r) = Self::existing(host, &id)? { return Ok(r); }
        Self::recheck(host, &candidate.base)?;
        if !candidate.checked.added_caps.is_empty() {
            let result = host.ledger().submit_file(commit, hash, nonce, patch, candidate.checked.clone());
            return published(host, result, &id, "approval_pending").map(receipt);
        }

        let code = self.prepare3(host, &candidate)?;
        let publication = Self::recheck(host, &candidate.base).and_then(|()| {
            let result = host.ledger().submit_file(commit, hash, nonce, patch, candidate.checked.clone());
            published(host, result, &id, "dispatch_unresolved")
        });
        self.complete3(host, &id, code, candidate, publication)
    }

    pub(super) fn approve3(&self, id: &Hash, expected: Option<&Approval>) -> Result<Receipt, RpcError> {
        let (file, approval) = {
            let mut guard = self.lock();
            let host = guard.as_mut().ok_or_else(|| busy(ServiceStatus::Recovering, "shutting_down"))?;
            let ledger = host.ledger();
            let (file, approval, _) = ledger.review_file(id).map_err(ledger_error)?;
            if expected.is_some_and(|expected| expected != &approval) {
                return Err(RpcError::with_reason("E_BAD_REQUEST", "approval does not match the recorded proposal", "approval_mismatch"));
            }
            let receipt = ledger.proposal(id).map_err(ledger_error)?;
            if !matches!(receipt, Receipt::Pending { .. }) { return Ok(receipt.clone()); }
            (file, approval)
        };
        let _reservation = self.transfers.admit(approval.patch.length).map_err(transfer_error)?;
        let candidate = self.candidate3(approval.base_commit, &approval.base_ir_hash, (&file, &approval.patch));

        let mut guard = self.lock();
        let host = guard.as_mut().ok_or_else(|| busy(ServiceStatus::Recovering, "shutting_down"))?;
        let current = host.ledger().proposal(id).map_err(ledger_error)?;
        if !matches!(current, Receipt::Pending { .. }) { return Ok(current.clone()); }
        let candidate = candidate.and_then(|candidate| {
            Self::recheck(host, &candidate.base)?;
            if candidate.checked.ir_hash != approval.candidate_ir_hash || candidate.checked.added_caps != approval.added_caps {
                return Err(rpc("E_PATCH_STALE_BASE", "the candidate or capability delta no longer matches the reviewed proposal",
                    details(json!({"proposal_id": id}))));
            }
            Ok(candidate)
        });
        let candidate = match candidate {
            Ok(candidate) => candidate,
            // A transient refusal before dispatch leaves the pending proposal available.
            Err(e) if matches!(e.code.as_str(), "E_CELL_BUSY" | "E_TRANSFER_LIMIT" | "E_STORE_WRITE" | "E_CC_FAILED") => return Err(e),
            Err(e) => {
                let result = host.ledger().reject_recheck(id, e);
                return published(host, result, id, "dispatch_unresolved").map(receipt);
            }
        };
        let code = self.prepare3(host, &candidate)?;
        let publication = Self::recheck(host, &candidate.base).and_then(|()| {
            let result = host.ledger().approve(id);
            published(host, result, id, "dispatch_unresolved")
        });
        self.complete3(host, id, code, candidate, publication)
    }

    pub(super) fn deny(host: &mut ManagedHost, id: &Hash) -> Result<Receipt, RpcError> {
        let current = host.ledger().proposal(id).map_err(ledger_error)?;
        if !matches!(current, Receipt::Pending { .. }) { return Ok(current.clone()); }
        if host.status() != ServiceStatus::Ready { return Err(busy(host.status(), "host_unavailable")); }
        let result = host.ledger().deny(id);
        published(host, result, id, "dispatch_unresolved").map(receipt)
    }
}
