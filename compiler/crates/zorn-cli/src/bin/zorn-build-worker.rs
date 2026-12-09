//! Private compiler child of one managed build job, not an agent endpoint. The launcher supplies
//! a clean toolchain environment and a fresh private working directory per job (discard on
//! failure).
//!
//! Without arguments it is the legacy one-shot job: stdin carries one JSON Job through EOF and
//! stdout one bounded JSON reply. Only a successful build publishes `candidate.zornbundle/`; its
//! qualified binary is named by the manifest.
//!
//! With `--wire3 [REPLY_LIMIT]` it is one private wire 3 job (DESIGN.md §8.5.1, "Private wire 3"):
//! NDJSON on stdin/stdout, negotiated with offer `[3]`, exactly one `job_open`, the shared upload
//! verbs for its text inputs, one `job_finish {}` and `get_chunk` for the one qualified native
//! binary. Inputs and outputs live only in the working directory and only for the job's lifetime.

use std::io::{self, Read, Write};
use std::path::Path;
use std::os::unix::fs::DirBuilderExt;
use std::process::ExitCode;

use zorn_cli::managed_wire::{Hash, RESPONSE_FRAME_LIMIT, SOURCE_LIMIT, encode_frame};
use zorn_cli::output::{Ctx, EXIT_DIAGNOSTICS, EXIT_REFUSED, Failure};
use zorn_cli::pipeline::{self, Live, LiveBase, Scratch, Verified};
use zorn_cli::reuse_store;
use zorn_codegen_c::BundleReport;
use zorn_ir::{FinalIr, ProgramIr};
use zorn_syntax::{CellMemberKind, PatchItemKind};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const REPLY_LIMIT: usize = 8 << 20;
const BUNDLE: &str = "candidate.zornbundle";

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Job {
    Seed { source: String, granted: Vec<String>, build: bool, #[serde(default)] cache_limit: u64,
        #[serde(default)] native_limit: u64, #[serde(default)] native_reuse: Option<String> },
    Patch { base_source: String, base_ir_hash: Hash, granted: Vec<String>, source: String, build: bool,
        #[serde(default)] cache_limit: u64, #[serde(default)] reuse: Option<String>,
        #[serde(default)] native_limit: u64, #[serde(default)] native_reuse: Option<String> },
}

fn build_limit() -> Failure {
    Failure::new(EXIT_DIAGNOSTICS, "E_CC_FAILED", "worker frame exceeds job limit", json!({"reason":"build_limit"}))
}

fn check_size(ir: &FinalIr) -> Result<(), Failure> {
    if ir.source.len() <= SOURCE_LIMIT { return Ok(()); }
    Err(Failure::new(EXIT_REFUSED, "E_BAD_REQUEST", "canonical source exceeds 1 MiB", json!({"reason":"source_limit"})))
}

fn delta(ir: &FinalIr, granted: &[String]) -> Vec<String> {
    let mut missing: Vec<_> = ir.manifest.caps.iter().filter(|c| !granted.contains(c)).cloned().collect();
    missing.sort_unstable();
    missing
}

/// A program that passed every check of its job, ready for native compilation.
enum Checked {
    Seed { ir: ProgramIr, program: FinalIr },
    Patch { live: Live, verified: Verified, added: Vec<String> },
}

impl Checked {
    fn program(&self) -> &FinalIr {
        match self {
            Checked::Seed { program, .. } => program,
            Checked::Patch { verified, .. } => verified.outcome.merged.as_ref().expect("checked_patch requires a merged program"),
        }
    }

    /// `cell`, `ir_hash`, `state_type_hash` and the sorted `added_caps` of the checked program.
    fn facts(&self) -> Value {
        let ir = self.program();
        let added: &[String] = match self { Checked::Seed { .. } => &[], Checked::Patch { added, .. } => added };
        json!({"cell":ir.manifest.cell_name, "ir_hash":ir.ir_hash, "state_type_hash":ir.manifest.state_type_hash,
            "added_caps":added})
    }

    fn compile(&self, dir: &Path) -> Result<BundleReport, Failure> {
        match self {
            Checked::Seed { ir, .. } => pipeline::build(ir, dir),
            Checked::Patch { live, verified, .. } => pipeline::build_patch(live, verified, dir),
        }
    }
}

const NATIVE_CACHE_ROOT: &str = "/job/work/.cache/zorn";

fn restore_native(bytes: Option<&[u8]>, limit: u64) {
    if let Some(bytes) = bytes.filter(|_| limit != 0) {
        if std::fs::DirBuilder::new().recursive(true).mode(0o700).create(NATIVE_CACHE_ROOT).is_err() { return; }
        if !zorn_codegen_c::native_cache::restore_snapshot(Path::new(NATIVE_CACHE_ROOT), bytes, limit) {
            let _ = std::fs::remove_dir_all(Path::new(NATIVE_CACHE_ROOT).join("native-fragments"));
        }
    }
}

fn native_snapshot(limit: u64) -> Option<Vec<u8>> {
    (limit != 0).then(|| zorn_codegen_c::native_cache::snapshot(Path::new(NATIVE_CACHE_ROOT), limit)).flatten()
}

#[cfg(feature = "bench-managed")]
fn report_native() {
    if let Ok(record) = std::fs::read_to_string("native-timings.json") {
        eprintln!("zorn_native {}", record.trim());
    }
}

#[cfg(not(feature = "bench-managed"))]
fn report_native() {}

#[cfg(test)]
thread_local! { static COLD_BASE_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

/// Verify a seed or an exact captured base and patch. A validated operator pack supplies the
/// already-verified base; current grants, patch lineage and the merged program are still checked.
/// `size_limit` applies the legacy 1 MiB canonical program policy, which wire 3 does not have.
fn check(ctx: &mut Ctx, program: &str, patch: Option<(Hash, String)>, granted: Vec<String>, size_limit: bool,
    reuse: Option<&[u8]>, cache_limit: u64) -> Result<(Checked, Vec<(String, Vec<u8>)>), Failure>
{
    let cached = patch.as_ref().and_then(|(hash, _)| {
        reuse.filter(|bytes| bytes.len() as u64 <= cache_limit)
            .and_then(|bytes| reuse_store::decode_pack(bytes, hash.as_str()))
    }).filter(|cached| cached.source == program
        && (!size_limit || cached.source.len() <= SOURCE_LIMIT)
        && cached.manifest.caps.iter().all(|cap| granted.contains(cap)));
    #[cfg(feature = "bench-managed")]
    let cached_base = cached.is_some();
    let mut packs = Vec::new();
    let live = if let Some(cached) = cached {
        Live { ir: cached.ir, cell_name: cached.manifest.cell_name.clone(), ir_hash: cached.ir_hash, granted, native_platform: None,
            generation: Value::Null, base: Some(Box::new(LiveBase { ir_json: cached.ir_json, source: cached.source,
                manifest: cached.manifest, certificates: cached.certificates, store: None })) }
    } else {
        #[cfg(test)]
        COLD_BASE_CHECKS.with(|count| count.set(count.get() + 1));
        let ast = pipeline::parse_bytes(ctx, program.as_bytes(), if patch.is_some() { "<base>" } else { "<seed>" })?;
        let (ir, certificates) = if cache_limit == 0 {
            (pipeline::check(ctx, ast)?, None)
        } else {
            let (ir, certificates) = pipeline::check_certified(ctx, ast)?;
            (ir, Some(certificates))
        };
        let base = pipeline::finalize(&ir)?;
        if size_limit { check_size(&base)?; }
        let missing = delta(&base, &granted);
        if !missing.is_empty() {
            return Err(Failure::new(EXIT_REFUSED, "E_CAP_NOT_GRANTED", "program requires capabilities outside durable grants", json!({"missing":missing})));
        }
        if let Some(certificates) = &certificates {
            if let Some(pack) = reuse_store::encode_pack(&base.ir_hash, &base.ir_json, &base.source, &base.manifest,
                &ir.expression_types, Some(certificates)).filter(|p| p.len() as u64 <= cache_limit) {
                packs.push((base.ir_hash.clone(), pack));
            }
        }
        if patch.is_none() { return Ok((Checked::Seed { ir, program: base }, packs)); }
        let live_base = (cache_limit != 0).then(|| Box::new(LiveBase { ir_json: base.ir_json, source: base.source,
            manifest: base.manifest.clone(), certificates, store: None }));
        Live { ir, cell_name: base.manifest.cell_name, ir_hash: base.ir_hash, granted, native_platform: None, generation: Value::Null, base: live_base }
    };
    let (hash, source) = patch.expect("seed returned above");
    // verify_patch diagnoses the merged program, including any inherited warnings.
    ctx.diagnostics.clear();
    if hash.as_str() != live.ir_hash {
        return Err(Failure::new(EXIT_REFUSED, "E_PATCH_STALE_BASE", "base source does not match the proposal anchor",
            json!({"expected":live.ir_hash, "actual":hash})));
    }
    let ast = pipeline::parse_bytes(ctx, source.as_bytes(), "<patch>")?;
    let patch = pipeline::into_patch(ctx, ast)?;
    // Only the last caps declaration replaces the base ceiling. This hypothetical extension
    // is for verification only; report the actual delta from the checked, merged manifest.
    let requested = patch.kind.items.iter().rev().find_map(|item| match &item.kind {
        PatchItemKind::Member(CellMemberKind::Caps(caps)) => Some(caps.as_slice()), _ => None,
    }).unwrap_or(&[]);
    let verified = pipeline::checked_patch(ctx, source, live.verify(&patch, requested))?;
    #[cfg(feature = "bench-managed")]
    eprintln!("zorn_reuse {} {} {} {}", cached_base, verified.outcome.reuse.check.units,
        verified.outcome.reuse.check.units_checked, verified.outcome.reuse.check.units_reused);
    let merged = verified.outcome.merged.as_ref().expect("checked_patch requires a merged program");
    if size_limit { check_size(merged)?; }
    let added = delta(merged, &live.granted);
    if let Some(certified) = &verified.outcome.certified {
        if let Some(pack) = reuse_store::encode_pack(&merged.ir_hash, &merged.ir_json, &merged.source, &merged.manifest,
            &certified.slots, Some(&certified.certificates)).filter(|p| p.len() as u64 <= cache_limit) {
            packs.push((merged.ir_hash.clone(), pack));
        }
    }
    Ok((Checked::Patch { live, verified, added }, packs))
}

fn frame(ctx: &Ctx, ok: bool, result: Option<Value>, error: Option<Value>) -> Result<Vec<u8>, Failure> {
    #[derive(Serialize)]
    struct Reply<'a> {
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        result: Option<Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<Value>,
        diagnostics: &'a [zorn_syntax::Diagnostic],
    }
    encode_frame(&Reply { ok, result, error, diagnostics: &ctx.diagnostics }, REPLY_LIMIT).map_err(|_| build_limit())
}

fn run(ctx: &mut Ctx) -> Result<Vec<u8>, Failure> {
    // The private request can contain both an escaped public patch and an escaped canonical base.
    let mut bytes = Vec::new();
    io::stdin().take(RESPONSE_FRAME_LIMIT as u64 + 1).read_to_end(&mut bytes).map_err(|e| Failure::io("stdin", "read", &e))?;
    if bytes.len() > RESPONSE_FRAME_LIMIT { return Err(build_limit()); }
    let job: Job = serde_json::from_slice(&bytes).map_err(|e| Failure::new(EXIT_REFUSED, "E_BAD_REQUEST", e.to_string(), json!({})))?;
    drop(bytes);
    let (program, granted, build, patch, cache_limit, reuse, native_limit, native_reuse) = match job {
        Job::Seed { source, granted, build, cache_limit, native_limit, native_reuse } =>
            (source, granted, build, None, cache_limit, None, native_limit, native_reuse),
        Job::Patch { base_source, base_ir_hash, granted, source, build, cache_limit, reuse, native_limit, native_reuse } =>
            (base_source, granted, build, Some((base_ir_hash, source)), cache_limit,
                reuse.and_then(|s| zorn_cli::managed_transfer::base64_decode(&s)), native_limit, native_reuse),
    };
    let (checked, packs) = check(ctx, &program, patch, granted, true, reuse.as_deref(), cache_limit)?;
    let reply = frame(ctx, true, Some(checked.facts()), None)?;
    if build {
        let native_reuse = native_reuse.and_then(|s| zorn_cli::managed_transfer::base64_decode(&s));
        restore_native(native_reuse.as_deref(), native_limit);
        // Same filesystem as the final directory. Never expose a partly written bundle.
        let tmp = Path::new("candidate.tmp");
        std::fs::create_dir(tmp).map_err(|e| Failure::io(tmp, "create", &e))?;
        let stage = Scratch(tmp.to_owned());
        checked.compile(&stage.0)?;
        std::fs::rename(&stage.0, BUNDLE).map_err(|e| Failure::io(BUNDLE, "publish", &e))?;
        report_native();
        if let Some(pack) = native_snapshot(native_limit) { let _ = std::fs::write("cache-native", pack); }
    }
    for (hash, pack) in packs { let _ = std::fs::write(format!("cache-{hash}"), pack); }
    Ok(reply)
}

fn legacy_main() -> ExitCode {
    let mut ctx = Ctx::new(true, None);
    let (reply, exit) = match run(&mut ctx) {
        Ok(reply) => (reply, 0),
        Err(e) => {
            let failure_frame = |ctx: &Ctx, e: Failure| {
                frame(ctx, false, None, Some(json!({"code":e.code, "message":e.message, "details":e.details})))
            };
            let exit = e.exit;
            match failure_frame(&ctx, e) {
                Ok(reply) => (reply, exit),
                Err(limit) => {
                    ctx.diagnostics.clear();
                    (failure_frame(&ctx, limit).expect("fixed limit error fits a frame"), EXIT_DIAGNOSTICS)
                }
            }
        }
    };
    if io::stdout().lock().write_all(&reply).is_err() { return ExitCode::FAILURE; }
    ExitCode::from(exit)
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let args: Option<Vec<&str>> = args.iter().map(|a| a.to_str()).collect();
    match args.as_deref() {
        Some([]) => legacy_main(),
        Some(["--wire3"]) => wire3::serve(REPLY_LIMIT),
        Some(["--wire3", limit]) => match limit.parse::<usize>() {
            Ok(limit) if (1..=REPLY_LIMIT).contains(&limit) => wire3::serve(limit),
            _ => usage(),
        },
        _ => usage(),
    }
}

fn usage() -> ExitCode {
    eprintln!("usage: zorn-build-worker [--wire3 [REPLY_LIMIT]]");
    ExitCode::from(2)
}

mod wire3 {
    use std::fs::File;
    use std::io::{self, Read, Seek, SeekFrom, Write};
    use std::path::Path;
    use std::process::ExitCode;

    use zorn_cli::managed_transfer::{
        Artifact, Download, Empty, GetChunk, Incoming, Kind, Negotiation, PutChunk, TransferError, TransferId, TransferRef,
        Upload, encode_reply, new_transfer_id, params, read_request,
    };
    use zorn_cli::managed_wire::{Hash, RpcError, encode_frame};
    use zorn_cli::output::{Ctx, Failure};
    use zorn_cli::pipeline::Scratch;
    use serde::Deserialize;
    use serde_json::value::RawValue;
    use serde_json::{Map, Value, json};

    use super::{check, native_snapshot, report_native, restore_native};

    /// Room the native descriptor and the envelope need beside the checked facts.
    const NATIVE_HEADROOM: usize = 1024;
    const NATIVE_STAGE: &str = "native.tmp";

    #[derive(Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
    enum JobOpen {
        Seed { seed: Artifact, granted: Vec<String>, build: bool, #[serde(default)] cache_limit: u64,
            #[serde(default)] native_reuse: Option<Artifact>, #[serde(default)] native_limit: u64 },
        Patch {
            base: Artifact,
            // The worker checks the base by content; the commit is the supervisor's concern.
            #[serde(rename = "base_commit")]
            _base_commit: u64,
            base_ir_hash: Hash,
            patch: Artifact,
            granted: Vec<String>,
            build: bool,
            #[serde(default)]
            reuse: Option<Artifact>,
            #[serde(default)]
            cache_limit: u64,
            #[serde(default)]
            native_reuse: Option<Artifact>,
            #[serde(default)]
            native_limit: u64,
        },
    }

    /// One input role and its text upload; `None` once closed or discarded by a failed seal.
    struct Slot {
        role: &'static str,
        id: TransferId,
        upload: Option<Upload>,
    }

    struct Job {
        slots: Vec<Slot>,
        granted: Vec<String>,
        build: bool,
        base_ir_hash: Option<Hash>,
        cache_limit: u64,
        native_limit: u64,
    }

    struct Worker {
        job: Option<Job>,
        finished: bool,
        native: Option<(TransferId, Download)>,
        caches: Vec<(TransferId, Download)>,
        reply_limit: usize,
    }

    fn bad_request(reason: &str, message: &str) -> RpcError {
        RpcError::with_reason("E_BAD_REQUEST", message, reason)
    }

    fn reply_overflow(limit: usize) -> RpcError {
        RpcError {
            code: "E_CC_FAILED".into(),
            message: "worker reply exceeds its limit".into(),
            details: Map::from_iter([("reason".into(), json!("build_limit")), ("limit".into(), json!("reply")),
                ("bytes".into(), json!(limit))]),
        }
    }

    fn rpc(failure: Failure) -> RpcError {
        let details = match failure.details { Value::Object(m) => m, _ => Map::new() };
        RpcError { code: failure.code, message: failure.message, details }
    }

    /// Errors the job reports when the scratch filesystem or the file-size ceiling is exhausted
    /// (`ENOSPC`, `EFBIG` under `LC_ALL=C`).
    fn scratch_exhausted(e: &RpcError) -> bool {
        matches!(e.code.as_str(), "E_IO" | "E_CC_FAILED") && {
            let text = format!("{} {}", e.message, Value::Object(e.details.clone()));
            text.contains("No space left on device") || text.contains("File too large")
        }
    }

    fn read_text(file: &File) -> io::Result<String> {
        let mut reader = file;
        reader.seek(SeekFrom::Start(0))?;
        let mut text = String::new();
        reader.read_to_string(&mut text)?;
        Ok(text)
    }

    impl Worker {
        fn dispatch(&mut self, method: &str, raw: &RawValue) -> Result<Value, RpcError> {
            match method {
                "job_open" => self.open(params(raw)?),
                "job_finish" => {
                    let Empty {} = params(raw)?;
                    self.finish()
                }
                "put_chunk" => {
                    let p: PutChunk = params(raw)?;
                    let next = self.upload(&p.transfer_id)?.put(&p.chunk)?;
                    Ok(json!({"next_offset": next}))
                }
                "put_status" => {
                    let p: TransferRef = params(raw)?;
                    let (next, sealed) = self.upload(&p.transfer_id)?.status();
                    Ok(json!({"next_offset": next, "sealed": sealed}))
                }
                "put_seal" => {
                    let p: TransferRef = params(raw)?;
                    self.upload(&p.transfer_id)?;
                    let slot = self.slot(&p.transfer_id).expect("checked above");
                    match slot.upload.as_mut().expect("checked above").seal() {
                        Ok(artifact) => Ok(json!({"artifact": artifact})),
                        Err((e, discarded)) => {
                            if discarded { slot.upload = None; }
                            Err(e.into())
                        }
                    }
                }
                "get_chunk" => {
                    let p: GetChunk = params(raw)?;
                    let chunk = self.download(&p.transfer_id)?.get(p.offset, p.length)?;
                    Ok(serde_json::to_value(chunk).expect("chunks serialize"))
                }
                "transfer_close" => {
                    let p: TransferRef = params(raw)?;
                    if self.native.as_ref().is_some_and(|(id, _)| *id == p.transfer_id) {
                        self.native = None;
                    } else if let Some(index) = self.caches.iter().position(|(id, _)| *id == p.transfer_id) {
                        self.caches.remove(index);
                    } else if let Some(slot) = self.slot(&p.transfer_id) {
                        // Aborts a staged upload; a closed input can no longer finish the job.
                        slot.upload = None;
                    }
                    Ok(json!({}))
                }
                _ => Err(RpcError::with_reason("E_UNKNOWN_METHOD", "method is not available on this endpoint", "unknown_method")),
            }
        }

        fn slot(&mut self, id: &TransferId) -> Option<&mut Slot> {
            self.job.as_mut()?.slots.iter_mut().find(|s| s.id == *id)
        }

        /// Scope before state: a handle this job never issued, or one already closed, is unknown.
        fn upload(&mut self, id: &TransferId) -> Result<&mut Upload, TransferError> {
            if self.native.as_ref().is_some_and(|(native, _)| native == id) {
                return Err(TransferError::state("wrong_direction", None));
            }
            if self.caches.iter().any(|(cache, _)| cache == id) {
                return Err(TransferError::state("wrong_direction", None));
            }
            self.slot(id).and_then(|s| s.upload.as_mut()).ok_or_else(TransferError::unknown)
        }

        fn download(&mut self, id: &TransferId) -> Result<&Download, TransferError> {
            if self.slot(id).is_some_and(|s| s.upload.is_some()) {
                return Err(TransferError::state("wrong_direction", None));
            }
            if let Some((_, download)) = self.caches.iter().find(|(cache, _)| cache == id) {
                return Ok(download);
            }
            match &self.native {
                Some((native, download)) if native == id => Ok(download),
                _ => Err(TransferError::unknown()),
            }
        }

        fn open(&mut self, open: JobOpen) -> Result<Value, RpcError> {
            if self.job.is_some() {
                return Err(bad_request("job_open", "this worker already opened its job"));
            }
            let (mut roles, granted, build, base_ir_hash, cache_limit, native_limit, native_reuse) = match open {
                JobOpen::Seed { seed, granted, build, cache_limit, native_limit, native_reuse } =>
                    (vec![("seed", seed)], granted, build, None, cache_limit, native_limit, native_reuse),
                JobOpen::Patch { base, base_ir_hash, patch, granted, build, reuse, cache_limit, native_limit, native_reuse, .. } => {
                    let mut roles = vec![("base", base), ("patch", patch)];
                    if let Some(reuse) = reuse { roles.push(("reuse", reuse)); }
                    (roles, granted, build, Some(base_ir_hash), cache_limit, native_limit, native_reuse)
                }
            };
            if let Some(reuse) = native_reuse { roles.push(("native_reuse", reuse)); }
            if !granted.windows(2).all(|p| p[0] < p[1]) {
                return Err(bad_request("invalid_params", "granted must be a sorted set"));
            }
            let mut slots = Vec::new();
            let mut result = Map::new();
            for (role, artifact) in roles {
                let id = new_transfer_id().map_err(|e| RpcError::from(TransferError::store(&e)))?;
                let path = format!("input-{role}");
                let optional = matches!(role, "reuse" | "native_reuse");
                let upload = Upload::create(Path::new(&path), artifact, if optional { Kind::Binary } else { Kind::Text });
                let upload = if optional { upload.ok() } else {
                    Some(upload.map_err(|e| RpcError::from(TransferError::store(&e)))?)
                };
                result.insert(role.into(), json!(id));
                slots.push(Slot { role, id, upload });
            }
            self.job = Some(Job { slots, granted, build, base_ir_hash, cache_limit, native_limit });
            Ok(Value::Object(result))
        }

        fn finish(&mut self) -> Result<Value, RpcError> {
            let Some(job) = &self.job else {
                return Err(bad_request("no_job", "job_finish before job_open"));
            };
            if self.finished {
                return Err(bad_request("job_finish", "this worker already finished its job"));
            }
            for slot in &job.slots {
                if matches!(slot.role, "reuse" | "native_reuse") { continue; }
                match &slot.upload {
                    Some(u) if u.status().1 => {}
                    Some(u) => return Err(TransferError::state("incomplete", Some(u.status().0)).into()),
                    None => return Err(TransferError::state("incomplete", None).into()),
                }
            }
            self.finished = true;
            let mut ctx = Ctx::new(true, None);
            match self.compile(&mut ctx) {
                Ok(result) => Ok(result),
                Err(failure) => {
                    let mut e = rpc(failure);
                    if scratch_exhausted(&e) {
                        return Err(RpcError {
                            code: "E_CC_FAILED".into(),
                            message: "build job exhausted its scratch space".into(),
                            details: Map::from_iter([("reason".into(), json!("build_limit")), ("limit".into(), json!("scratch"))]),
                        });
                    }
                    e.details.insert("diagnostics".into(), json!(ctx.diagnostics));
                    Err(e)
                }
            }
        }

        fn compile(&mut self, ctx: &mut Ctx) -> Result<Value, Failure> {
            let job = self.job.as_mut().expect("finish checked the job");
            let text = |role: &str| -> Result<String, Failure> {
                let slot = job.slots.iter().find(|s| s.role == role).expect("job roles");
                let file = slot.upload.as_ref().and_then(Upload::sealed_file).expect("finish checked the seal");
                read_text(file).map_err(|e| Failure::io(format!("input-{role}"), "read", &e))
            };
            let (program, patch) = match &job.base_ir_hash {
                None => (text("seed")?, None),
                Some(hash) => (text("base")?, Some((hash.clone(), text("patch")?))),
            };
            let reuse = job.slots.iter_mut().find(|s| s.role == "reuse").and_then(|slot| {
                let upload = slot.upload.take()?;
                let mut file = upload.sealed_file()?;
                file.seek(SeekFrom::Start(0)).ok()?;
                let mut bytes = Vec::new();
                file.read_to_end(&mut bytes).ok()?;
                Some(bytes)
            });
            let native_reuse = job.slots.iter_mut().find(|s| s.role == "native_reuse").and_then(|slot| {
                let upload = slot.upload.take()?;
                if upload.declared().length > job.native_limit { return None; }
                let mut file = upload.sealed_file()?;
                file.seek(SeekFrom::Start(0)).ok()?;
                let mut bytes = Vec::new();
                file.read_to_end(&mut bytes).ok()?;
                Some(bytes)
            });
            let (checked, packs) = check(ctx, &program, patch, job.granted.clone(), false, reuse.as_deref(), job.cache_limit)?;
            drop(program);
            let mut result = checked.facts();
            result["diagnostics"] = json!(ctx.diagnostics);
            // Refuse before any native tool runs when the facts alone cannot fit a reply.
            let probe = json!({"v": 3, "id": "x".repeat(128), "ok": true, "result": result});
            if encode_frame(&probe, self.reply_limit.saturating_sub(NATIVE_HEADROOM)).is_err() {
                ctx.diagnostics.clear();
                let e = reply_overflow(self.reply_limit);
                return Err(Failure::new(1, e.code, e.message, Value::Object(e.details)));
            }
            if !job.build {
                self.add_caches(&mut result, packs);
                return Ok(result);
            }
            restore_native(native_reuse.as_deref(), job.native_limit);
            let stage = Path::new(NATIVE_STAGE);
            std::fs::create_dir(stage).map_err(|e| Failure::io(stage, "create", &e))?;
            let stage = Scratch(stage.to_owned());
            let report = checked.compile(&stage.0)?;
            report_native();
            let native_pack = native_snapshot(job.native_limit);
            // Pin the one qualified binary by descriptor; the staging directory goes away, so
            // nothing can name or rewrite the served bytes.
            let file = File::open(&report.binary).map_err(|e| Failure::io(&report.binary, "open", &e))?;
            let download = Download::pin(file).map_err(|e| Failure::io(&report.binary, "read", &e))?;
            drop(stage);
            let id = new_transfer_id().map_err(|e| Failure::io("getrandom", "read", &e))?;
            result["native"] = json!({"transfer_id": id, "artifact": download.artifact()});
            self.native = Some((id, download));
            if let Some(pack) = native_pack {
                if let Ok(download) = Download::pin_bytes(Path::new("cache-native"), &pack) {
                    if let Ok(id) = new_transfer_id() {
                        result["native_cache"] = json!({"transfer_id": id, "artifact": download.artifact()});
                        self.caches.push((id, download));
                    }
                }
            }
            self.add_caches(&mut result, packs);
            Ok(result)
        }

        fn add_caches(&mut self, result: &mut Value, packs: Vec<(String, Vec<u8>)>) {
            let mut refs = Vec::new();
            for (hash, pack) in packs {
                let Ok(download) = Download::pin_bytes(Path::new(&format!("cache-{hash}")), &pack) else { continue };
                let Ok(id) = new_transfer_id() else { continue };
                refs.push(json!({"ir_hash": hash, "transfer_id": id, "artifact": download.artifact()}));
                self.caches.push((id, download));
            }
            if !refs.is_empty() { result["caches"] = json!(refs); }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use zorn_cli::managed_transfer::Chunk;

        #[test]
        fn missing_optional_reuse_upload_does_not_block_job() {
            let scratch = Scratch::new("worker-optional-reuse").unwrap();
            let seed = include_str!("../../tests/fixtures/counter.zorn");
            let mut ctx = Ctx::new(true, None);
            let (base, _) = check(&mut ctx, seed, None, vec![], false, None, 0).unwrap();
            let program = base.program();
            let hash: Hash = program.ir_hash.parse().unwrap();
            let patch = include_str!("../../tests/fixtures/patch_step3.zorn").replace("{{ir_hash}}", hash.as_str());
            let mut slots = Vec::new();
            for (role, bytes) in [("base", program.source.as_bytes()), ("patch", patch.as_bytes())] {
                let id = new_transfer_id().unwrap();
                let mut upload = Upload::create(&scratch.0.join(role), Artifact::of(bytes), Kind::Text).unwrap();
                upload.put(&Chunk::new(0, bytes)).unwrap();
                upload.seal().unwrap();
                slots.push(Slot { role, id, upload: Some(upload) });
            }
            slots.push(Slot { role: "reuse", id: new_transfer_id().unwrap(), upload: None });
            let mut worker = Worker { job: Some(Job { slots, granted: vec![], build: false,
                base_ir_hash: Some(hash), cache_limit: 0, native_limit: 0 }), finished: false, native: None, caches: Vec::new(), reply_limit: 8 << 20 };
            assert!(worker.finish().is_ok());
        }
    }

    /// Serve one job on stdin/stdout until EOF or a protocol close. Dropping the worker removes
    /// every staged input; the pinned native binary has no name left.
    pub fn serve(reply_limit: usize) -> ExitCode {
        let stdin = io::stdin();
        let mut input = stdin.lock();
        let mut out = io::stdout().lock();
        let mut negotiation = Negotiation::new(&[3], reply_limit);
        let mut worker = Worker { job: None, finished: false, native: None, caches: Vec::new(), reply_limit };
        let overflow = reply_overflow(reply_limit);
        loop {
            let Ok(Some(line)) = read_request(&mut input) else { return ExitCode::SUCCESS };
            let frame = match negotiation.accept(&line) {
                Incoming::Reply(frame) => frame,
                Incoming::Close(frame) => {
                    if let Some(frame) = frame {
                        let _ = out.write_all(&frame).and_then(|_| out.flush());
                    }
                    return ExitCode::SUCCESS;
                }
                Incoming::Request { id, method, params } => {
                    let reply = worker.dispatch(&method, &params);
                    encode_reply(3, &id, reply.as_ref(), reply_limit, &overflow)
                }
            };
            if out.write_all(&frame).and_then(|_| out.flush()).is_err() {
                return ExitCode::FAILURE;
            }
        }

    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validated_base_reuses_units_without_changing_results() {
        let seed = include_str!("../../tests/fixtures/counter.zorn");
        let patch = include_str!("../../tests/fixtures/patch_step3.zorn");
        let mut uncached_ctx = Ctx::new(true, None);
        let (uncached, _) = check(&mut uncached_ctx, seed, None, vec![], false, None, 0).unwrap();
        let mut ctx = Ctx::new(true, None);
        let (base, packs) = check(&mut ctx, seed, None, vec![], false, None, 1 << 20).unwrap();
        assert_eq!(uncached.program().ir_json, base.program().ir_json);
        assert_eq!(json!(uncached_ctx.diagnostics), json!(ctx.diagnostics));
        let program = base.program();
        let hash: Hash = program.ir_hash.parse().unwrap();
        let source = program.source.clone();
        let patch = patch.replace("{{ir_hash}}", hash.as_str());
        let pack = &packs.iter().find(|(h, _)| h == hash.as_str()).unwrap().1;
        assert!(reuse_store::decode_pack(pack, hash.as_str()).is_some());

        let mut cold_ctx = Ctx::new(true, None);
        COLD_BASE_CHECKS.with(|count| count.set(0));
        let (cold, _) = check(&mut cold_ctx, &source, Some((hash.clone(), patch.clone())), vec![], false, None, 0).unwrap();
        assert_eq!(COLD_BASE_CHECKS.with(|count| count.get()), 1);
        let mut warm_ctx = Ctx::new(true, None);
        let (warm, _) = check(&mut warm_ctx, &source, Some((hash, patch)), vec![], false, Some(pack), 1 << 20).unwrap();
        assert_eq!(COLD_BASE_CHECKS.with(|count| count.get()), 1);
        assert_eq!(cold.facts(), warm.facts());
        assert_eq!(json!(cold_ctx.diagnostics), json!(warm_ctx.diagnostics));
        assert_eq!(cold.program().ir_json, warm.program().ir_json);
        let Checked::Patch { verified, .. } = warm else { panic!("expected patch") };
        assert!(verified.outcome.reuse.check.units_reused > 0);
    }
}
