use zorn_cli::managed_ledger::*;
use zorn_cli::managed_wire::{
    Decision, Hash, RESPONSE_FRAME_LIMIT, Receipt, RpcError, SubmitParams, VerifyResult,
};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt, symlink};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

struct Store(PathBuf);
impl Store {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "zorn-ledger-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
    fn init(&self) -> Ledger {
        Ledger::bootstrap(&self.0, identity()).unwrap()
    }
    fn open(&self) -> io::Result<Ledger> {
        Ledger::reopen(&self.0, "counter")
    }
    fn journal(&self) -> PathBuf {
        self.0.join("control/ledger.ndjson")
    }
    fn objects(&self) -> PathBuf {
        self.0.join("control/objects")
    }
    fn append(&self, bytes: &[u8]) {
        OpenOptions::new()
            .append(true)
            .open(self.journal())
            .unwrap()
            .write_all(bytes)
            .unwrap();
    }
}
impl Drop for Store {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn hash(n: u8) -> Hash {
    format!("{n:064x}").parse().unwrap()
}
fn identity() -> Identity {
    Identity {
        cell: "counter".into(),
        seed_hash: hash(1),
        seed_grants: vec![],
        seed_source_length: None,
        seed_source_hash: None,
    }
}
fn params(n: u8) -> SubmitParams {
    SubmitParams {
        source: "// private review: λ\r\npatch counter base #00000001 {}\n".into(),
        base_commit: 1,
        base_ir_hash: hash(1),
        nonce: format!("{n:032x}").parse().unwrap(),
    }
}
fn checked(grant: bool) -> VerifyResult {
    VerifyResult {
        ir_hash: hash(1),
        added_caps: if grant { vec!["log".into()] } else { vec![] },
    }
}
fn error(code: &str) -> RpcError {
    RpcError::with_reason(code, "operation failed", "test")
}

#[test]
fn exact_review_idempotence_and_denial_never_touch_the_host_store() {
    let store = Store::new();
    let mut l = store.init();
    let p = params(1);
    let id = p.proposal_id("counter");
    let q = params(2);
    let other = q.proposal_id("counter");
    let cell = store.0.join("cell");
    DirBuilder::new().mode(0o700).create(&cell).unwrap();
    fs::write(cell.join("journal.ndjson"), "host owned\n").unwrap();
    assert!(matches!(
        l.submit(&p, checked(true)).unwrap(),
        Publication::Recorded(Receipt::Pending { .. })
    ));
    assert_eq!(
        l.submit(&q, checked(true)).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert!(matches!(
        l.submit(&q, checked(false)).unwrap(),
        Publication::Recorded(Receipt::Dispatching { .. })
    ));
    assert_eq!(
        l.approve(&id).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(fs::read_dir(store.objects()).unwrap().count(), 1);
    let done = Receipt::Committed {
        proposal_id: other.clone(),
        commit_id: 7,
        generation: 2,
    };
    l.finish(done.clone()).unwrap();
    let denial = match l.deny(&id).unwrap() {
        Publication::Recorded(r @ Receipt::Denied { .. }) => r,
        x => panic!("{x:?}"),
    };
    drop(l);
    let mut l = store.open().unwrap();
    let before = fs::read(store.journal()).unwrap();
    assert_eq!(l.identity(), &identity());
    assert_eq!(l.proposal(&id).unwrap(), &denial);
    assert_eq!(
        l.submit(&p, checked(false)).unwrap(),
        Publication::Existing(denial.clone())
    );
    assert_eq!(l.approve(&id).unwrap(), Publication::Existing(denial));
    assert_eq!(
        l.submit(&q, checked(true)).unwrap(),
        Publication::Existing(done.clone())
    );
    assert!(l.finish(done).is_err());
    let review = l.review(&id).unwrap();
    assert_eq!(
        (
            review.source,
            review.base_commit,
            review.base_ir_hash,
            review.candidate_ir_hash,
            review.added_caps,
            review.decision
        ),
        (
            p.source,
            1,
            hash(1),
            hash(1),
            vec!["log".to_string()],
            Decision::Denied
        )
    );
    let public = serde_json::to_string(l.proposal(&id).unwrap()).unwrap();
    assert!(!public.contains("private review") && !public.contains(p.nonce.as_str()));
    assert_eq!(before, fs::read(store.journal()).unwrap());
    assert_eq!(
        fs::read(cell.join("journal.ndjson")).unwrap(),
        b"host owned\n"
    );
}

#[test]
fn committed_base_cannot_be_replaced_by_a_stale_intent_or_approval() {
    let s = Store::new();
    let mut l = s.init();
    let pending = params(1);
    let pending_id = pending.proposal_id("counter");
    l.submit(&pending, checked(true)).unwrap();
    let direct = params(2);
    l.submit(&direct, checked(false)).unwrap();
    l.finish(Receipt::Committed {
        proposal_id: direct.proposal_id("counter"),
        commit_id: 7,
        generation: 2,
    })
    .unwrap();
    drop(l);
    let mut l = s.open().unwrap();
    let prefix = fs::read(s.journal()).unwrap();

    // Same program hash after a repair is not the same base commit.
    assert!(l.submit(&params(3), checked(false)).is_err());
    assert!(l.approve(&pending_id).is_err());
    let mut next = params(4);
    next.base_commit = 7;
    next.base_ir_hash = hash(2);
    assert!(l.submit(&next, checked(false)).is_err());
    assert_eq!(fs::read(s.journal()).unwrap(), prefix);
    assert_eq!(l.pending().unwrap(), Some(&pending_id));
    assert_eq!(l.dispatching().unwrap(), None);

    next.base_ir_hash = hash(1);
    l.submit(&next, checked(false)).unwrap();
    let next_id = next.proposal_id("counter");
    assert!(
        l.finish(Receipt::Committed {
            proposal_id: next_id.clone(),
            commit_id: 9,
            generation: 2,
        })
        .is_err()
    );
    let commit = Receipt::Committed {
        proposal_id: next_id.clone(),
        commit_id: 9,
        generation: 3,
    };
    l.finish(commit.clone()).unwrap();
    drop(l);
    assert_eq!(s.open().unwrap().proposal(&next_id).unwrap(), &commit);
}

#[test]
fn oversized_intent_does_not_publish_its_source() {
    let s = Store::new();
    let mut l = s.init();
    let p = params(1);
    let checked = VerifyResult {
        ir_hash: hash(1),
        added_caps: vec!["x".repeat(RESPONSE_FRAME_LIMIT + 4096)],
    };
    assert!(l.submit(&p, checked).is_err());
    drop(l);
    assert_eq!(
        s.open()
            .unwrap()
            .proposal(&p.proposal_id("counter"))
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound
    );
    assert!(fs::read_dir(s.objects()).unwrap().next().is_none());
}

fn no_space(_: Boundary) -> io::Result<()> {
    Err(io::Error::from_raw_os_error(libc::ENOSPC))
}
#[test]
fn known_failures_before_object_rename_or_append_publish_no_receipt() {
    for boundary in [Boundary::BeforeObjectRename, Boundary::BeforeAppend] {
        let store = Store::new();
        let mut l = store.init();
        let p = params(1);
        let id = p.proposal_id("counter");
        let before = fs::read(store.journal()).unwrap();
        l.set_write_hook(if boundary == Boundary::BeforeObjectRename {
            |b| {
                if b == Boundary::BeforeObjectRename {
                    no_space(b)
                } else {
                    Ok(())
                }
            }
        } else {
            |b| {
                if b == Boundary::BeforeAppend {
                    no_space(b)
                } else {
                    Ok(())
                }
            }
        });
        assert_eq!(
            l.submit(&p, checked(true)).unwrap_err().raw_os_error(),
            Some(libc::ENOSPC)
        );
        if boundary == Boundary::BeforeObjectRename {
            assert!(fs::read_dir(store.objects()).unwrap().next().is_none());
        }
        assert_eq!(l.proposal(&id).unwrap_err().kind(), io::ErrorKind::NotFound);
        drop(l);
        let mut l = store.open().unwrap();
        assert_eq!(fs::read(store.journal()).unwrap(), before);
        assert!(l.identity().seed_grants.is_empty() && !store.0.join("cell").exists());
        assert!(matches!(
            l.submit(&p, checked(true)).unwrap(),
            Publication::Recorded(Receipt::Pending { .. })
        ));
    }
}
#[test]
fn approval_and_dispatch_survive_as_one_record_or_neither() {
    for (before_sync, survives) in [(true, false), (true, true), (false, true)] {
        let store = Store::new();
        let mut l = store.init();
        let p = params(1);
        let id = p.proposal_id("counter");
        l.submit(&p, checked(true)).unwrap();
        let pending_len = fs::metadata(store.journal()).unwrap().len();
        l.set_write_hook(if before_sync {
            |b| {
                if b == Boundary::BeforeSync {
                    no_space(b)
                } else {
                    Ok(())
                }
            }
        } else {
            |b| {
                if b == Boundary::AfterSync {
                    Err(io::Error::other("lost acknowledgement"))
                } else {
                    Ok(())
                }
            }
        });
        assert!(l.approve(&id).is_err());
        assert!(l.proposal(&id).is_err() && l.deny(&id).is_err());
        drop(l);
        if !survives {
            OpenOptions::new()
                .write(true)
                .open(store.journal())
                .unwrap()
                .set_len(pending_len + 5)
                .unwrap();
        }
        let mut l = store.open().unwrap();
        if survives {
            assert_eq!(l.review(&id).unwrap().decision, Decision::Approved);
            assert_eq!(l.dispatching().unwrap(), Some(&id));
            assert!(matches!(
                l.approve(&id).unwrap(),
                Publication::Existing(Receipt::Dispatching { .. })
            ));
            assert!(
                l.finish(Receipt::Failed {
                    proposal_id: id.clone(),
                    error: error("E_TRANSPORT")
                })
                .is_err()
            );
            let mut indefinite = error("E_STORE_WRITE");
            indefinite.details.insert("indeterminate".into(), true.into());
            assert!(
                l.finish(Receipt::Failed {
                    proposal_id: id.clone(),
                    error: indefinite,
                })
                .is_err()
            );
            l.finish(Receipt::NotCommitted {
                proposal_id: id.clone(),
                error: error("E_STORE_WRITE"),
            })
            .unwrap();
        } else {
            assert_eq!(fs::metadata(store.journal()).unwrap().len(), pending_len);
            assert_eq!(l.pending().unwrap(), Some(&id));
            assert_eq!(l.review(&id).unwrap().decision, Decision::Pending);
            assert!(l.reject_recheck(&id, error("E_CELL_BUSY")).is_err());
            assert_eq!(l.pending().unwrap(), Some(&id));
            l.reject_recheck(&id, error("E_PATCH_STALE_BASE")).unwrap();
        }
        drop(l);
        let l = store.open().unwrap();
        assert!(matches!(
            (survives, l.proposal(&id).unwrap()),
            (true, Receipt::NotCommitted { .. }) | (false, Receipt::Failed { .. })
        ));
        assert_eq!(
            (l.dispatching().unwrap(), l.pending().unwrap()),
            (None, None)
        );
    }
}

#[test]
fn bootstrap_is_private_exclusive_and_bound_to_cell_seed_and_grants() {
    let store = Store::new();
    fs::write(store.0.join("foreign"), "x").unwrap();
    assert!(Ledger::bootstrap(&store.0, identity()).is_err());
    fs::remove_file(store.0.join("foreign")).unwrap();
    let l = store.init();
    assert!(matches!(store.open(), Err(e) if e.kind() == io::ErrorKind::WouldBlock));
    drop(l);
    let prefix = fs::read(store.journal()).unwrap();
    store.append(b"torn");
    let staged = store.objects().join(".writing");
    fs::write(&staged, b"unpublished").unwrap();
    for wrong in [
        Identity {
            cell: "other".into(),
            ..identity()
        },
        Identity {
            seed_hash: hash(3),
            ..identity()
        },
        Identity {
            seed_grants: vec!["log".into()],
            ..identity()
        },
    ] {
        assert!(Ledger::bootstrap(&store.0, wrong).is_err());
        assert!(fs::read(store.journal()).unwrap().ends_with(b"torn"));
        assert!(staged.exists());
    }
    assert!(Ledger::reopen(&store.0, "other").is_err());
    drop(store.init());
    assert_eq!(fs::read(store.journal()).unwrap(), prefix);
    assert!(!staged.exists());
    let alias = Store::new();
    symlink(&store.0, alias.0.join("alias")).unwrap();
    assert!(Ledger::reopen(&alias.0.join("alias"), "counter").is_err());
    fs::set_permissions(store.journal(), fs::Permissions::from_mode(0o644)).unwrap();
    assert!(store.open().is_err());
    fs::set_permissions(store.journal(), fs::Permissions::from_mode(0o600)).unwrap();
    fs::rename(store.journal(), store.0.join("control/saved")).unwrap();
    symlink("saved", store.journal()).unwrap();
    assert!(store.open().is_err());
}

#[test]
fn bootstrap_resumes_only_its_own_unpublished_prefix() {
    let s = Store::new();
    drop(s.init());
    let row = fs::read(s.journal()).unwrap();
    use sha2::{Digest, Sha256};
    let staging = s.0.join(format!(".bootstrap-{:x}", Sha256::digest(&row)));
    fs::rename(s.0.join("control"), &staging).unwrap();
    fs::write(staging.join("ledger.ndjson"), &row[..12]).unwrap();
    assert!(
        Ledger::bootstrap(
            &s.0,
            Identity {
                seed_hash: hash(4),
                ..identity()
            }
        )
        .is_err()
    );
    assert!(s.open().is_err());
    let l = s.init();
    assert_eq!(l.identity(), &identity());
    assert_eq!(fs::read(s.journal()).unwrap(), row);
}

#[test]
fn corrupted_complete_lines_and_conflicting_objects_fail_closed() {
    let s = Store::new();
    let mut l = s.init();
    let p = params(1);
    let id = p.proposal_id("counter");
    l.submit(&p, checked(true)).unwrap();
    l.deny(&id).unwrap();
    drop(l);
    let prefix = fs::read(s.journal()).unwrap();
    s.append(b"broken\npartial");
    assert!(s.open().is_err());
    assert!(fs::read(s.journal()).unwrap().ends_with(b"broken\npartial"));
    fs::write(s.journal(), &prefix).unwrap();
    // Correct sequence and checksum, but a second terminal transition is impossible.
    let event = format!(r#"{{"op":"operator_deny","id":"{id}"}}"#);
    use sha2::{Digest, Sha256};
    let sum = Sha256::digest(format!("[4,{event}]"));
    s.append(format!("[4,{event},\"{sum:x}\"]\n").as_bytes());
    assert!(s.open().is_err());
    fs::write(s.journal(), &prefix).unwrap();
    let mut l = s.open().unwrap();
    let path = fs::read_dir(s.objects())
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::write(&path, "different").unwrap();
    assert!(l.submit(&params(2), checked(false)).is_err());
    drop(l);
    assert!(s.open().is_err());
    assert_eq!(fs::read(s.journal()).unwrap(), prefix);
    fs::remove_file(&path).unwrap();
    symlink(s.journal(), path).unwrap();
    assert!(s.open().is_err());
}

#[test]
fn missing_review_source_is_not_an_unknown_proposal_or_a_publishable_decision() {
    let s = Store::new();
    let mut l = s.init();
    let p = params(1);
    let id = p.proposal_id("counter");
    l.submit(&p, checked(true)).unwrap();
    let prefix = fs::read(s.journal()).unwrap();
    let object = fs::read_dir(s.objects())
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::remove_file(&object).unwrap();
    assert_eq!(l.review(&id).unwrap_err().kind(), io::ErrorKind::InvalidData);
    assert!(l.deny(&id).is_err());
    drop(l);
    assert!(s.open().is_err());
    assert_eq!(fs::read(s.journal()).unwrap(), prefix);

    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(object)
        .unwrap()
        .write_all(p.source.as_bytes())
        .unwrap();
    let l = s.open().unwrap();
    assert_eq!(l.review(&id).unwrap().source, p.source);
    assert_eq!(l.pending().unwrap(), Some(&id));
}

#[test]
fn restart_attempts_and_latch_survive_until_explicit_reset() {
    let s = Store::new();
    let mut l = s.init();
    for _ in 0..3 {
        l.record_restart(RestartEvent::Attempt).unwrap();
    }
    assert!(l.record_restart(RestartEvent::Attempt).is_err());
    l.record_restart(RestartEvent::Latch).unwrap();
    drop(l);
    let mut l = s.open().unwrap();
    assert_eq!(
        l.restart_budget().unwrap(),
        RestartBudget {
            attempts: 3,
            crash_loop: true
        }
    );
    assert!(l.record_restart(RestartEvent::HealthyReset).is_err());
    l.record_restart(RestartEvent::OperatorReset).unwrap();
    l.record_restart(RestartEvent::Attempt).unwrap();
    l.record_restart(RestartEvent::HealthyReset).unwrap();
    drop(l);
    assert_eq!(
        s.open().unwrap().restart_budget().unwrap(),
        RestartBudget::default()
    );
}

// --- Wire 3 transfer contract (§8.5.1 "Wire 3 durability") ---

const MARKER: &str = r#"{"op":"transfer_contract","version":3}"#;
const ROOT: &str = r#"{"op":"supervisor_root","commit_id":1}"#;

const SEED: &[u8] = &[b'x'; 42];

fn bootstrap3(s: &Store, identity: Identity) -> io::Result<Ledger> {
    let scratch = Store::new();
    let path = scratch.0.join("seed.zorn");
    fs::write(&path, SEED)?;
    Ledger::bootstrap_wire3(&s.0, identity, &fs::File::open(path)?)
}

fn wire3_identity() -> Identity {
    Identity {
        seed_source_length: Some(42),
        seed_source_hash: Some(zorn_cli::managed_transfer::Artifact::of(SEED).sha256),
        ..identity()
    }
}
/// A complete record with the ledger's sequence and digest envelope.
fn craft(seq: u64, event: &str) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    let sum = Sha256::digest(format!("[{seq},{event}]"));
    format!("[{seq},{event},\"{sum:x}\"]\n").into_bytes()
}
fn err<T>(r: io::Result<T>) -> io::Error {
    r.err().expect("operation should fail")
}
fn rows(s: &Store) -> Vec<String> {
    fs::read_to_string(s.journal())
        .unwrap()
        .split_inclusive('\n')
        .map(String::from)
        .collect()
}
/// The event object of a complete record (inverse of `craft`).
fn event_of(row: &str) -> &str {
    let start = row.find(',').unwrap() + 1;
    &row[start..row.len() - r#","0000000000000000000000000000000000000000000000000000000000000000"]"#.len() - 1]
}
fn legacy_identity_event() -> String {
    format!(
        r#"{{"op":"operator_bootstrap","identity":{{"cell":"counter","seed_hash":"{}","seed_grants":[]}}}}"#,
        hash(1)
    )
}
fn wire3_identity_event() -> String {
    format!(
        r#"{{"op":"operator_bootstrap","identity":{{"cell":"counter","seed_hash":"{}","seed_grants":[],"seed_source_length":42,"seed_source_hash":"{}"}}}}"#,
        hash(1),
        zorn_cli::managed_transfer::Artifact::of(SEED).sha256
    )
}
fn rooted_legacy() -> Store {
    let s = Store::new();
    drop(s.init());
    s.append(&craft(2, ROOT));
    s
}
fn refused(s: &Store, journal: &[u8]) {
    fs::write(s.journal(), journal).unwrap();
    assert!(s.open().is_err(), "accepted {}", String::from_utf8_lossy(journal));
    // Fail closed: a complete row is never repaired or truncated away.
    assert_eq!(fs::read(s.journal()).unwrap(), journal);
}

#[test]
fn fresh_wire3_store_records_the_contract_before_its_identity() {
    let s = Store::new();
    for invalid in [
        identity(),
        Identity { seed_source_hash: None, ..wire3_identity() },
        Identity { seed_source_length: None, ..wire3_identity() },
    ] {
        let e = err(bootstrap3(&s, invalid));
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
    }
    assert_eq!(
        err(Ledger::bootstrap(&s.0, wire3_identity())).kind(),
        io::ErrorKind::InvalidInput
    );
    assert!(fs::read_dir(&s.0).unwrap().next().is_none());

    let l = bootstrap3(&s, wire3_identity()).unwrap();
    assert!(l.transfer_contract());
    drop(l);
    let r = rows(&s);
    assert_eq!(r.len(), 2);
    assert_eq!(r[0].as_bytes(), craft(1, MARKER));
    assert_eq!(r[1].as_bytes(), craft(2, &wire3_identity_event()));
    let before = fs::read(s.journal()).unwrap();

    let mut l = s.open().unwrap();
    assert!(l.transfer_contract());
    assert_eq!(l.identity(), &wire3_identity());
    l.enable_transfer_contract().unwrap();
    drop(l);
    drop(bootstrap3(&s, wire3_identity()).unwrap());
    for wrong in [
        Identity { seed_source_length: Some(43), ..wire3_identity() },
        Identity { seed_source_hash: Some(hash(8)), ..wire3_identity() },
        Identity { seed_grants: vec!["log".into()], ..wire3_identity() },
    ] {
        let e = err(bootstrap3(&s, wrong));
        assert_eq!((e.kind(), e.to_string().as_str()), (io::ErrorKind::InvalidInput, "seed identity mismatch"));
    }
    let e = err(Ledger::bootstrap(&s.0, identity()));
    assert_eq!((e.kind(), e.to_string().as_str()), (io::ErrorKind::InvalidInput, "seed identity mismatch"));
    assert_eq!(fs::read(s.journal()).unwrap(), before);

    // Intents after the marker carry the exact patch byte length.
    let p = params(1);
    let mut l = s.open().unwrap();
    l.submit(&p, checked(true)).unwrap();
    drop(l);
    let r = rows(&s);
    assert!(r[2].contains(&format!(r#""source_length":{},"nonce""#, p.source.len())), "{}", r[2]);
    let l = s.open().unwrap();
    assert_eq!(l.review(&p.proposal_id("counter")).unwrap().source, p.source);
}

#[test]
fn interrupted_wire3_bootstrap_retries_only_with_its_descriptor() {
    use sha2::{Digest, Sha256};
    let s = Store::new();
    drop(bootstrap3(&s, wire3_identity()).unwrap());
    let all = fs::read(s.journal()).unwrap();
    let staging = s.0.join(format!(".bootstrap-{:x}", Sha256::digest(&all)));
    fs::rename(s.0.join("control"), &staging).unwrap();
    let first = all.iter().position(|b| *b == b'\n').unwrap() + 1;
    for cut in [5, first, first + 10] {
        fs::write(staging.join("ledger.ndjson"), &all[..cut]).unwrap();
        for wrong in [
            Identity { seed_source_length: Some(43), ..wire3_identity() },
            Identity { seed_source_hash: Some(hash(8)), ..wire3_identity() },
            Identity { seed_hash: hash(3), ..wire3_identity() },
            Identity { seed_grants: vec!["log".into()], ..wire3_identity() },
        ] {
            assert!(bootstrap3(&s, wrong).is_err());
        }
        assert!(Ledger::bootstrap(&s.0, identity()).is_err());
        assert!(s.open().is_err());
        assert_eq!(fs::read(staging.join("ledger.ndjson")).unwrap(), &all[..cut]);
    }
    let l = bootstrap3(&s, wire3_identity()).unwrap();
    assert!(l.transfer_contract());
    assert_eq!(fs::read(s.journal()).unwrap(), all);
    drop(l);

    // Nor can an interrupted legacy bootstrap be completed as wire 3.
    let legacy = Store::new();
    drop(legacy.init());
    let row = fs::read(legacy.journal()).unwrap();
    let staging = legacy.0.join(format!(".bootstrap-{:x}", Sha256::digest(&row)));
    fs::rename(legacy.0.join("control"), &staging).unwrap();
    fs::write(staging.join("ledger.ndjson"), &row[..12]).unwrap();
    assert!(bootstrap3(&legacy, wire3_identity()).is_err());
    let l = legacy.init();
    assert!(!l.transfer_contract());
    assert_eq!(fs::read(legacy.journal()).unwrap(), row);
}

#[test]
fn legacy_store_reopens_byte_identically() {
    let s = Store::new();
    let mut l = s.init();
    assert!(!l.transfer_contract());
    let p = params(1);
    l.submit(&p, checked(true)).unwrap();
    drop(l);
    let before = fs::read(s.journal()).unwrap();
    let r = rows(&s);
    assert_eq!(r[0].as_bytes(), craft(1, &legacy_identity_event()));
    assert!(!r[1].contains("source_length"));
    assert_eq!(craft(2, event_of(&r[1])), r[1].as_bytes());
    let l = s.open().unwrap();
    assert!(!l.transfer_contract());
    assert_eq!(l.review(&p.proposal_id("counter")).unwrap().source, p.source);
    drop(l);
    drop(s.init());
    assert_eq!(fs::read(s.journal()).unwrap(), before);
}

#[test]
fn legacy_upgrade_requires_root_and_reconciled_dispatch_and_is_sticky() {
    let s = Store::new();
    let mut l = s.init();
    let before = fs::read(s.journal()).unwrap();
    assert_eq!(l.enable_transfer_contract().unwrap_err().kind(), io::ErrorKind::InvalidInput);
    assert!(!l.transfer_contract());
    assert_eq!(fs::read(s.journal()).unwrap(), before);
    let pending = params(1);
    let pending_id = pending.proposal_id("counter");
    l.submit(&pending, checked(true)).unwrap(); // seq 2, legacy pending intent
    drop(l);
    s.append(&craft(3, ROOT));
    let mut l = s.open().unwrap();
    let direct = params(2);
    let direct_id = direct.proposal_id("counter");
    l.submit(&direct, checked(false)).unwrap(); // seq 4, dispatching
    let before = fs::read(s.journal()).unwrap();
    assert_eq!(l.enable_transfer_contract().unwrap_err().kind(), io::ErrorKind::InvalidInput);
    assert!(!l.transfer_contract());
    assert_eq!(fs::read(s.journal()).unwrap(), before);
    l.finish(Receipt::Committed { proposal_id: direct_id, commit_id: 7, generation: 2 })
        .unwrap(); // seq 5
    l.enable_transfer_contract().unwrap(); // seq 6
    assert!(l.transfer_contract());
    let marked = fs::read(s.journal()).unwrap();
    l.enable_transfer_contract().unwrap();
    assert_eq!(fs::read(s.journal()).unwrap(), marked);
    assert_eq!(rows(&s)[5].as_bytes(), craft(6, MARKER));

    // A legacy intent is still decided after the marker; a new intent records its length.
    l.deny(&pending_id).unwrap(); // seq 7
    let mut next = params(3);
    next.base_commit = 7;
    l.submit(&next, checked(false)).unwrap(); // seq 8
    drop(l);
    let r = rows(&s);
    assert!(!r[1].contains("source_length") && !r[3].contains("source_length"));
    assert!(r[7].contains(&format!(r#""source_length":{},"#, next.source.len())));
    let after = fs::read(s.journal()).unwrap();
    let mut l = s.open().unwrap();
    assert!(l.transfer_contract());
    l.enable_transfer_contract().unwrap();
    assert!(matches!(l.proposal(&pending_id).unwrap(), Receipt::Denied { .. }));
    drop(l);
    // The committed legacy root keeps its original identity.
    let l = s.init();
    assert!(l.transfer_contract());
    assert_eq!(l.identity(), &identity());
    drop(l);
    assert!(bootstrap3(&s, wire3_identity()).is_err());
    assert_eq!(fs::read(s.journal()).unwrap(), after);
}

#[test]
fn upgrade_is_refused_while_uncertain_and_uses_the_append_boundaries() {
    let s = rooted_legacy();
    let mut l = s.open().unwrap();
    l.set_write_hook(|b| if b == Boundary::AfterSync { Err(io::Error::other("lost")) } else { Ok(()) });
    assert!(l.record_restart(RestartEvent::Attempt).is_err());
    let before = fs::read(s.journal()).unwrap();
    assert!(l.enable_transfer_contract().is_err());
    assert!(!l.transfer_contract());
    assert_eq!(fs::read(s.journal()).unwrap(), before);
    drop(l);

    let mut l = s.open().unwrap();
    l.set_write_hook(|b| if b == Boundary::BeforeAppend { no_space(b) } else { Ok(()) });
    assert_eq!(l.enable_transfer_contract().unwrap_err().raw_os_error(), Some(libc::ENOSPC));
    assert!(!l.transfer_contract());
    assert_eq!(fs::read(s.journal()).unwrap(), before);
    // Not durable yet: the marker row is written but its sync failed.
    l.set_write_hook(|b| if b == Boundary::BeforeSync { no_space(b) } else { Ok(()) });
    assert!(l.enable_transfer_contract().is_err());
    assert!(!l.transfer_contract());
    assert!(l.enable_transfer_contract().is_err() && l.submit(&params(1), checked(true)).is_err());
    drop(l);
    let l = s.open().unwrap();
    assert!(l.transfer_contract());
    assert_eq!(rows(&s).last().unwrap().as_bytes(), craft(4, MARKER));
}

#[test]
fn torn_marker_row_is_repaired_like_any_tail() {
    let s = rooted_legacy();
    let unmarked = fs::read(s.journal()).unwrap();
    let mut l = s.open().unwrap();
    l.enable_transfer_contract().unwrap();
    drop(l);
    let marked = fs::read(s.journal()).unwrap();
    fs::write(s.journal(), &marked[..marked.len() - 5]).unwrap();
    let mut l = s.open().unwrap();
    assert!(!l.transfer_contract());
    assert_eq!(fs::read(s.journal()).unwrap(), unmarked);
    l.enable_transfer_contract().unwrap();
    drop(l);
    assert_eq!(fs::read(s.journal()).unwrap(), marked);
}

#[test]
fn intent_source_length_must_match_marker_state_and_object() {
    let p = params(1);
    let len_field = format!(r#""source_length":{},"#, p.source.len());

    let s = Store::new();
    let mut l = s.init();
    l.submit(&p, checked(true)).unwrap();
    drop(l);
    let r = rows(&s);
    let ev = event_of(&r[1]);
    assert_eq!(craft(2, ev), r[1].as_bytes());
    let present = ev.replacen(r#""nonce""#, &format!(r#"{len_field}"nonce""#), 1);
    refused(&s, &[r[0].as_bytes(), &craft(2, &present)].concat());
    fs::write(s.journal(), r.concat()).unwrap();
    drop(s.open().unwrap());

    let w = Store::new();
    let mut l = bootstrap3(&w, wire3_identity()).unwrap();
    l.submit(&p, checked(true)).unwrap();
    drop(l);
    let r = rows(&w);
    let ev = event_of(&r[2]);
    assert_eq!(craft(3, ev), r[2].as_bytes());
    assert!(ev.contains(&len_field));
    let prefix = r[..2].concat();
    for bad in [
        ev.replacen(&len_field, "", 1),
        ev.replacen(&len_field, &format!(r#""source_length":{},"#, p.source.len() + 1), 1),
        ev.replacen(&len_field, &format!(r#""source_length":{},"#, p.source.len() - 1), 1),
    ] {
        refused(&w, &[prefix.as_bytes(), &craft(3, &bad)].concat());
    }
    fs::write(w.journal(), r.concat()).unwrap();
    assert!(w.open().unwrap().transfer_contract());
}

#[test]
fn transfer_contract_rows_fail_closed_out_of_place() {
    let marker = |v: &str| format!(r#"{{"op":"transfer_contract","version":{v}}}"#);
    let s = Store::new();
    drop(s.init());
    let boot = fs::read(s.journal()).unwrap();
    let rooted = [boot.clone(), craft(2, ROOT)].concat();
    // Before the root, other versions, duplicates, unknown ops and unknown fields.
    refused(&s, &[boot.clone(), craft(2, MARKER)].concat());
    for version in ["4", "2", "0", "3.0", "\"3\""] {
        refused(&s, &[rooted.clone(), craft(3, &marker(version))].concat());
    }
    refused(&s, &[rooted.clone(), craft(3, MARKER), craft(4, MARKER)].concat());
    refused(&s, &[rooted.clone(), craft(3, r#"{"op":"transfer_contract_v4","version":3}"#)].concat());
    refused(&s, &[rooted.clone(), craft(3, r#"{"op":"transfer_contract","version":3,"x":1}"#)].concat());
    refused(&s, &[rooted.clone(), craft(3, &legacy_identity_event())].concat());
    fs::write(s.journal(), [rooted.clone(), craft(3, MARKER)].concat()).unwrap();
    assert!(s.open().unwrap().transfer_contract());

    // Not while a dispatch is unresolved at that position.
    fs::write(s.journal(), &rooted).unwrap();
    let mut l = s.open().unwrap();
    l.submit(&params(1), checked(false)).unwrap();
    drop(l);
    let dispatching = fs::read(s.journal()).unwrap();
    refused(&s, &[dispatching, craft(4, MARKER)].concat());

    // Wire 3 framing: seed source fields exactly when row 1 is the marker.
    let w = Store::new();
    drop(bootstrap3(&w, wire3_identity()).unwrap());
    let good = fs::read(w.journal()).unwrap();
    let half = format!(
        r#"{{"op":"operator_bootstrap","identity":{{"cell":"counter","seed_hash":"{}","seed_grants":[],"seed_source_hash":"{}"}}}}"#,
        hash(1),
        zorn_cli::managed_transfer::Artifact::of(SEED).sha256
    );
    let null = format!(
        r#"{{"op":"operator_bootstrap","identity":{{"cell":"counter","seed_hash":"{}","seed_grants":[],"seed_source_length":null,"seed_source_hash":null}}}}"#,
        hash(1)
    );
    for journal in [
        craft(1, &wire3_identity_event()),
        craft(1, MARKER),
        [craft(1, MARKER), craft(2, &legacy_identity_event())].concat(),
        [craft(1, MARKER), craft(2, &half)].concat(),
        [craft(1, MARKER), craft(2, &null)].concat(),
        [craft(1, &marker("4")), craft(2, &wire3_identity_event())].concat(),
        [craft(1, MARKER), craft(2, MARKER), craft(3, &wire3_identity_event())].concat(),
        [craft(1, MARKER), craft(2, &wire3_identity_event()), craft(3, ROOT), craft(4, MARKER)].concat(),
        [craft(1, &legacy_identity_event()), craft(2, ROOT), craft(3, MARKER), craft(4, &wire3_identity_event())].concat(),
    ] {
        refused(&w, &journal);
    }
    fs::write(w.journal(), &good).unwrap();
    assert!(w.open().unwrap().transfer_contract());
}

#[test]
fn large_referenced_patch_survives_an_uncertain_reply_and_detects_corruption() {
    use zorn_cli::managed_transfer::Artifact;
    use zorn_cli::managed_wire::SOURCE_LIMIT;
    use serde_json::json;
    use sha2::{Digest, Sha256};

    let s = Store::new();
    let scratch = Store::new();
    let mut ledger = bootstrap3(&s, wire3_identity()).unwrap();
    // In addition to quotes and control escapes, split a Unicode scalar at the hash reader's
    // chunk boundary and check the resulting ID against ordinary JSON serialization.
    let mut p = params(1);
    p.source = format!("{}élan\t\"\\\r\n{}", "x".repeat(8191), "x".repeat(SOURCE_LIMIT));
    let path = scratch.0.join("patch.zorn");
    fs::write(&path, &p.source).unwrap();
    let artifact = Artifact::of(p.source.as_bytes());
    let file = fs::File::open(&path).unwrap();
    let expected = serde_json::to_vec(&json!({"zorn":"proposal/v1", "base_commit":p.base_commit,
        "base_ir_hash":p.base_ir_hash, "cell":"counter", "nonce":p.nonce, "source":p.source})).unwrap();
    let id: Hash = format!("{:x}", Sha256::digest(expected)).parse().unwrap();
    assert_eq!(id, p.proposal_id("counter"));

    ledger.set_write_hook(|b| if b == Boundary::BeforeAppend { no_space(b) } else { Ok(()) });
    assert_eq!(ledger.submit_file(p.base_commit, &p.base_ir_hash, &p.nonce, (&file, &artifact), checked(true))
        .unwrap_err().raw_os_error(), Some(libc::ENOSPC));
    assert!(!s.objects().join(artifact.sha256.as_str()).exists());
    assert_eq!(ledger.proposal(&id).unwrap_err().kind(), io::ErrorKind::NotFound);
    ledger.set_write_hook(|b| if b == Boundary::AfterSync { Err(io::Error::other("reply lost")) } else { Ok(()) });
    assert!(ledger.submit_file(p.base_commit, &p.base_ir_hash, &p.nonce, (&file, &artifact), checked(true)).is_err());
    drop(ledger);

    let mut ledger = s.open().unwrap();
    assert_eq!(ledger.review(&id).unwrap_err().kind(), io::ErrorKind::FileTooLarge);
    let (review, approved, decision) = ledger.review_file(&id).unwrap();
    assert_eq!(approved.patch, artifact);
    assert_eq!(decision, Decision::Pending);
    assert_eq!(Artifact::of_file(&review).unwrap(), artifact);
    assert_eq!(ledger.submit_file(p.base_commit, &p.base_ir_hash, &p.nonce, (&file, &artifact), checked(true)).unwrap(),
        Publication::Existing(Receipt::Pending { proposal_id: id.clone() }));
    ledger.deny(&id).unwrap();
    drop(ledger);
    assert!(rows(&s).iter().all(|row| row.len() < 1024));

    let stored = s.objects().join(artifact.sha256.as_str());
    fs::write(stored, vec![b'X'; p.source.len()]).unwrap(); // same length, wrong digest
    assert_eq!(err(s.open()).kind(), io::ErrorKind::InvalidData);
}

#[test]
fn wire3_bootstrap_requires_the_exact_durable_seed_object() {
    let store = Store::new();
    let identity = wire3_identity();
    drop(bootstrap3(&store, identity.clone()).unwrap());
    let path = store.objects().join(identity.seed_source_hash.unwrap().as_str());
    assert_eq!(fs::read(&path).unwrap(), SEED);
    fs::remove_file(path).unwrap();
    assert_eq!(err(store.open()).kind(), io::ErrorKind::InvalidData);
}
