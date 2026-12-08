#![cfg(target_os = "linux")]

use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use zorn_cli::managed_host::{ManagedHost, Seed};
use zorn_cli::managed_ledger::{Identity, Ledger};
use zorn_cli::managed_wire::{Fault, HostStatus, ServiceStatus};
use zorn_cli::pipeline::Scratch;
use serde_json::{Value, json};

const CELL: &str = "counter";
const COUNTER: &str = include_str!("fixtures/counter.zorn");
const MS: Duration = Duration::from_millis(1);
const FIRST: Duration = Duration::from_millis(100);
const SECOND: Duration = Duration::from_secs(1);
const THIRD: Duration = Duration::from_secs(5);
const HEALTHY: Duration = Duration::from_secs(60);

/// A dropped root lock is released at once, but a test thread that forks a host or
/// builder at that moment holds a copy of every descriptor, and with it the root's
/// flock, until its exec closes them (tk-7bac92). The daemon opens its root once,
/// before it forks, so only these in-process reopens wait for that transient holder.
/// `File::try_lock` yields a bare kind; the library's own busy errors carry a message.
fn settled<T>(open: impl Fn() -> io::Result<T>) -> io::Result<T> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match open() {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && e.get_ref().is_none() && Instant::now() < deadline => thread::sleep(MS),
            result => return result,
        }
    }
}

fn locked<T>(result: io::Result<T>) -> bool {
    matches!(result, Err(e) if e.kind() == io::ErrorKind::WouldBlock)
}

struct Fixture {
    dir: Scratch,
    host: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let host = std::env::var_os("ZORN_HOST")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../runtime/build/zorn-host"));
        let host = host.canonicalize().unwrap_or_else(|e| {
            panic!("{}: {e}; run make -C runtime all first", host.display())
        });
        Self { dir: Scratch::new("managed-host").unwrap(), host }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.0.join(name)
    }

    fn private_dir(&self, name: &str) -> PathBuf {
        let path = self.path(name);
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        path
    }

    fn open(&self, root: &str, seed: Option<Seed>, now: Instant) -> ManagedHost {
        settled(|| ManagedHost::open(&self.host, &self.path(root), &self.path("run"), CELL, seed.clone(), || now)).unwrap()
    }

    fn worker(&self, name: &str, job: Value) -> (Value, PathBuf) {
        let dir = self.private_dir(name);
        let mut child = Command::new(env!("CARGO_BIN_EXE_zorn-build-worker"))
            .current_dir(&dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn().unwrap();
        serde_json::to_writer(child.stdin.take().unwrap(), &job).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(reply["ok"], true, "{reply}");
        (reply["result"].clone(), dir.join("candidate.zornbundle"))
    }

    fn seed(&self, name: &str, source: &str, grants: &[&str]) -> Seed {
        let (facts, bundle) = self.worker(name, json!({"kind":"seed", "granted":grants, "source":source, "build":true}));
        let manifest: Value = serde_json::from_slice(&fs::read(bundle.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest["ir_hash"], facts["ir_hash"]);
        Seed {
            identity: Identity {
                cell: facts["cell"].as_str().unwrap().into(),
                seed_hash: facts["ir_hash"].as_str().unwrap().parse().unwrap(),
                seed_grants: grants.iter().map(|g| (*g).into()).collect(),
                seed_source_length: None,
                seed_source_hash: None,
            },
            binary: bundle.join(manifest["binary"].as_str().unwrap()),
        }
    }
}

fn reaped(pid: u32) {
    let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::uninit();
    // WNOWAIT observes children without taking the supervisor's wait status.
    let result = unsafe { libc::waitid(libc::P_PID, pid, info.as_mut_ptr(), libc::WEXITED | libc::WNOHANG | libc::WNOWAIT) };
    assert_eq!((result, io::Error::last_os_error().raw_os_error()), (-1, Some(libc::ECHILD)), "host {pid} was not reaped");
}

fn crash(host: &mut ManagedHost, now: Instant) {
    let pid = host.pid().expect("running host");
    assert_eq!(unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) }, 0);
    let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::uninit();
    assert_eq!(unsafe { libc::waitid(libc::P_PID, pid, info.as_mut_ptr(), libc::WEXITED | libc::WNOWAIT) }, 0);
    host.poll(|| now).unwrap();
    assert_eq!(host.pid(), None);
    reaped(pid);
}

fn waiting(host: &mut ManagedHost, now: Instant) {
    host.poll(|| now).unwrap();
    assert_eq!(host.status(), ServiceStatus::Recovering);
    assert_eq!(host.pid(), None, "restarted before the backoff expired");
}

fn retry(host: &mut ManagedHost, now: Instant, delay: Duration) -> Instant {
    waiting(host, now + delay - MS);
    let due = now + delay;
    host.poll(|| due).unwrap();
    assert_eq!(host.status(), ServiceStatus::Ready);
    assert!(host.pid().is_some());
    due
}

fn parked(host: &mut ManagedHost) -> Fault {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let status = host.inspect().unwrap();
        assert_eq!(status.status, ServiceStatus::Ready);
        if status.host_status == Some(HostStatus::Parked) {
            return status.last_fault.expect("parked cell fault");
        }
        assert!(Instant::now() < deadline, "cell did not park: {status:?}");
        thread::sleep(5 * MS);
    }
}

#[test]
fn bootstraps_an_empty_private_root_and_reopens_without_the_seed_bundle() {
    let f = Fixture::new();
    let root = f.private_dir("store");
    let seed = f.seed("seed", COUNTER, &[]);
    let hash = seed.identity.seed_hash.clone();
    let now = Instant::now();
    let mut h = f.open("store", Some(seed), now);
    let pid = h.pid().unwrap();
    let inspect = h.inspect().unwrap();
    assert_eq!(inspect.cell, CELL);
    assert_eq!(inspect.status, ServiceStatus::Ready);
    assert_eq!(inspect.host_status, Some(HostStatus::Running));
    assert!(inspect.granted.as_ref().is_some_and(Vec::is_empty));
    let source = h.source().unwrap();
    assert_eq!(source.ir_hash, hash);
    assert_eq!(inspect.ir_hash, Some(source.ir_hash.clone()));
    assert_eq!(inspect.commit_id, Some(source.commit_id));
    assert!(source.text.contains("fn counter.step"));
    let saved = h.checkpoint().unwrap().unwrap();
    assert!(Path::new(&saved.path).starts_with(root.join("cell/checkpoints")));
    assert_eq!(fs::metadata(&saved.path).unwrap().len(), saved.bytes);
    assert!(saved.bytes > 0);
    assert!(root.join("control/ledger.ndjson").is_file());
    assert!(root.join("cell/journal.ndjson").is_file());
    for dir in [root.join("control"), root.join("cell"), f.path("run")] {
        assert_eq!(fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700, "{dir:?}");
    }
    for entry in fs::read_dir(f.path("run")).unwrap() {
        let path = entry.unwrap().path();
        assert!(!matches!(path.extension().and_then(|e| e.to_str()), Some("json" | "sock")), "unexpected host discovery entry: {path:?}");
    }
    assert!(locked(ManagedHost::open(&f.host, &root, &f.path("run"), CELL, None, || now)), "a second writer acquired the managed root");
    drop(h);
    reaped(pid);
    assert!(!f.path(&format!("run/host-{pid}.d")).exists(), "the reaped writer left its native copies");
    fs::remove_dir_all(f.path("seed")).unwrap();

    let mut reopened = f.open("store", None, now);
    let restored = reopened.inspect().unwrap();
    assert_eq!(restored.restored_tick, Some(saved.tick));
    assert_eq!(restored.commit_id, Some(source.commit_id));
    assert_eq!(reopened.source().unwrap(), source);
}

#[test]
fn uncertain_dispatch_sync_blocks_mutations_until_the_monitor_recovers() {
    use zorn_cli::managed_ledger::Boundary;
    use zorn_cli::managed_wire::{Receipt, SubmitParams, VerifyResult};

    let f = Fixture::new();
    let now = Instant::now();
    let mut h = f.open("store", Some(f.seed("seed", COUNTER, &[])), now);
    let pid = h.pid().unwrap();
    let base = h.source().unwrap();
    let proposal = SubmitParams { base_commit: base.commit_id, base_ir_hash: base.ir_hash.clone(),
        source: format!("patch counter base #{} {{}}", base.ir_hash), nonce: "a".repeat(32).parse().unwrap() };
    let id = proposal.proposal_id(CELL);
    let checked = VerifyResult { ir_hash: base.ir_hash.clone(), added_caps: vec![] };
    h.ledger().set_write_hook(|at| if at == Boundary::BeforeSync { Err(io::Error::other("sync cut")) } else { Ok(()) });
    assert!(h.ledger().submit(&proposal, checked).is_err());
    assert_eq!(h.inspect().unwrap().status, ServiceStatus::Recovering);
    assert_eq!(h.checkpoint().unwrap_err().kind(), io::ErrorKind::WouldBlock);
    assert_eq!(h.resume().unwrap_err().kind(), io::ErrorKind::WouldBlock);
    assert!(h.ledger().proposal(&id).is_err(), "unsynced dispatch escaped the ledger");

    h.ledger().set_write_hook(|_| Ok(()));
    h.poll(|| now).unwrap();
    reaped(pid);
    assert!(locked(Ledger::reopen(&f.path("store"), CELL)), "monitor released the store lock");
    retry(&mut h, now, FIRST);
    assert!(matches!(h.ledger().proposal(&id).unwrap(), Receipt::NotCommitted { .. }));
    assert_eq!(h.source().unwrap(), base);
}

#[test]
fn refuses_unmarked_wrong_seed_and_replaced_stores_before_host_exec() {
    let f = Fixture::new();
    let root = f.private_dir("store");
    let unmarked = f.private_dir("unmarked");
    let original = f.seed("seed", COUNTER, &[]);
    let changed = f.seed("changed", &COUNTER.replace("step_size: 1", "step_size: 2"), &[]);
    let grants = f.seed("grants", COUNTER, &["log"]);
    let again = || Seed { identity: original.identity.clone(), binary: original.binary.clone() };
    let replacement = || Seed { identity: changed.identity.clone(), binary: changed.binary.clone() };
    let probe = f.path("probe");
    fs::write(&probe, "#!/bin/sh\ntouch \"$0.started\"\nexit 97\n").unwrap();
    fs::set_permissions(&probe, fs::Permissions::from_mode(0o700)).unwrap();
    let now = Instant::now();
    let refused = |dir: &Path, cell: &str, seed: Option<Seed>| {
        assert!(settled(|| ManagedHost::open(&probe, dir, &f.path("run"), cell, seed.clone(), || now)).is_err(), "accepted {dir:?} as {cell}");
        assert!(!f.path("probe.started").exists(), "executed host for a refused store");
    };

    // Simulate interruption after the durable identity and before the first host start.
    refused(&root, CELL, None);
    drop(settled(|| Ledger::bootstrap(&root, original.identity.clone())).unwrap());
    refused(&root, CELL, Some(replacement()));
    refused(&root, CELL, Some(grants));
    assert!(!root.join("cell/journal.ndjson").exists());
    drop(f.open("store", Some(again()), now));
    refused(&root, "foreign", None);
    refused(&root, CELL, Some(replacement()));

    let cell = root.join("cell");
    let journal = fs::read(cell.join("journal.ndjson")).unwrap();
    fs::rename(&cell, unmarked.join("cell")).unwrap();
    refused(&unmarked, CELL, None);
    refused(&unmarked, CELL, Some(again()));
    assert!(!unmarked.join("control").exists());
    assert_eq!(fs::read(unmarked.join("cell/journal.ndjson")).unwrap(), journal);
    refused(&root, CELL, Some(again()));
    assert!(!cell.join("journal.ndjson").exists(), "a published root was reinitialized");

    // This donor has a valid journal and the right name, but a different root program.
    drop(f.open("donor", Some(changed), now));
    let donor_journal = fs::read(f.path("donor/cell/journal.ndjson")).unwrap();
    fs::rename(f.path("donor/cell"), &cell).unwrap();
    refused(&root, CELL, None);
    assert_eq!(fs::read(cell.join("journal.ndjson")).unwrap(), donor_journal);
}

#[test]
fn refuses_stale_and_forked_host_stores_with_the_same_root() {
    use zorn_cli::managed_wire::{Receipt, StateParams, SubmitParams, VerifyResult};

    let f = Fixture::new();
    let source = COUNTER.replace("s.count = s.count + s.step_size;", "s.count = s.count + 0;");
    let seed = f.seed("seed", &source, &[]);
    let now = Instant::now();
    drop(f.open("stale", Some(seed.clone()), now));

    let apply = |store: &str, build: &str, delta: u32| {
        let mut h = f.open(store, Some(seed.clone()), now);
        let base = h.source().unwrap();
        let ty = h.inspect().unwrap().state_type_hash.unwrap();
        let repair = format!(
            "patch counter base #{} {{ migrate CounterState#{ty} -> CounterState (old) {{
                return CounterState {{ count: old.count + {delta}, ..old }};
            }} }}", base.ir_hash);
        let (built, bundle) = f.worker(build, json!({
            "kind":"patch", "base_source":base.text, "base_ir_hash":base.ir_hash,
            "granted":[], "source":repair, "build":true,
        }));
        let submit = SubmitParams { base_commit: base.commit_id, base_ir_hash: base.ir_hash.clone(),
            source: repair, nonce: "a".repeat(32).parse().unwrap() };
        let id = submit.proposal_id(CELL);
        let checked = VerifyResult { ir_hash: built["ir_hash"].as_str().unwrap().parse().unwrap(), added_caps: vec![] };
        assert_eq!(checked.ir_hash, base.ir_hash, "the migration must leave the program hash unchanged");
        h.ledger().submit(&submit, checked.clone()).unwrap();
        let manifest: Value = serde_json::from_slice(&fs::read(bundle.join("manifest.json")).unwrap()).unwrap();
        let binary = bundle.join(manifest["binary"].as_str().unwrap());
        h.patch(&binary, &checked.ir_hash, &base.ir_hash, &format!("managed:{id}"), &[]).unwrap().unwrap();
        let commit = h.commits().unwrap().pop().unwrap();
        assert_eq!(commit.parent, Some(base.commit_id));
        h.ledger().finish(Receipt::Committed { proposal_id: id, commit_id: commit.commit_id,
            generation: commit.generation }).unwrap();
        let count = h.state(&StateParams { path: Some("count".into()), ..Default::default() })
            .unwrap().unwrap();
        assert_eq!(count.value.get(), delta.to_string());
        commit
    };
    let current = apply("store", "repair", 1);
    let fork = apply("fork", "repair-fork", 2);
    assert_eq!((current.commit_id, current.generation, current.candidate_ir_hash),
        (fork.commit_id, fork.generation, fork.candidate_ir_hash));
    assert_ne!(current.note, fork.note);
    let mut genuine = f.open("store", None, now);
    assert_eq!(genuine.source().unwrap().commit_id, current.commit_id);
    drop(genuine);

    fs::rename(f.path("store/cell"), f.path("current-cell")).unwrap();
    for replacement in ["stale", "fork"] {
        let replacement = f.path(replacement).join("cell");
        fs::rename(&replacement, f.path("store/cell")).unwrap();
        let result = settled(|| ManagedHost::open(&f.host, &f.path("store"), &f.path("run"), CELL, None, || now));
        assert!(matches!(result, Err(e) if e.kind() == io::ErrorKind::InvalidData &&
            e.to_string().contains("head disagrees with the control ledger")));
        fs::rename(f.path("store/cell"), replacement).unwrap();
    }
}

#[test]
fn deadline_parks_without_losing_repair_access_and_crash_restores_the_checkpoint() {
    let f = Fixture::new();
    let spinning = COUNTER.replace("s.count = s.count + s.step_size;", "s.count = s.count + s.step_size;\n    if s.count == 4 || s.count == 8 { while true { continue; } }");
    let seed = f.seed("spinning", &spinning, &[]);
    let now = Instant::now();
    let mut h = f.open("store", Some(seed), now);
    let pid = h.pid().unwrap();
    let fault = parked(&mut h);
    assert_eq!(fault.trap.as_deref(), Some("TRAP_DEADLINE"));
    assert_eq!(fault.phase, "step");
    assert!(!fault.tainted);
    h.poll(|| now + 2 * HEALTHY).unwrap();
    assert_eq!(h.pid(), Some(pid), "parked cell was restarted");
    let base = h.source().unwrap();
    let inspect = h.inspect().unwrap();
    assert_eq!(inspect.host_status, Some(HostStatus::Parked));
    assert_eq!(inspect.commit_id, Some(base.commit_id));
    assert_eq!(inspect.ir_hash.as_ref(), Some(&base.ir_hash));
    let repair = include_str!("fixtures/patch_step3.zorn").replace("{{ir_hash}}", base.ir_hash.as_str());
    let (built, _) = f.worker("repair", json!({
        "kind":"patch", "base_source":base.text, "base_ir_hash":base.ir_hash,
        "granted":inspect.granted.unwrap(), "source":repair, "build":true,
    }));
    assert_ne!(built["ir_hash"].as_str().unwrap(), base.ir_hash.as_str());
    assert_eq!(built["added_caps"], json!([]));

    let checkpoint = h.checkpoint().unwrap().unwrap();
    assert_eq!(checkpoint.tick, fault.tick);
    let now = now + 2 * HEALTHY;
    crash(&mut h, now);
    let now = retry(&mut h, now, FIRST);
    assert_eq!(h.inspect().unwrap().restored_tick, Some(checkpoint.tick));
    assert_eq!(h.source().unwrap(), base);
    let later = parked(&mut h);
    assert_eq!(later.generation, fault.generation);
    assert!(later.tick > checkpoint.tick, "test did not run any unsaved ticks");

    crash(&mut h, now);
    retry(&mut h, now, SECOND);
    assert_eq!(h.inspect().unwrap().restored_tick, Some(checkpoint.tick));
    assert_eq!(h.source().unwrap(), base);
}

#[test]
fn enforces_a_memory_budget_in_steady_steps() {
    let f = Fixture::new();
    let seed = f.seed("pressure", r#"
struct State { blocks: Arena<[u64; 1024]> }
cell counter { state: State; caps: []; }
fn counter.init() -> State { return State { blocks: arena_new() }; }
fn counter.step(inout s: State, dt: f64) -> void {
    if arena_len(in s.blocks) >= 8704 { return; }
    for i in 0u32..256 { arena_alloc(inout s.blocks, [0u64; 1024]); }
}
"#, &[]);
    let mut h = f.open("store", Some(seed), Instant::now());
    let fault = parked(&mut h);
    assert_eq!(fault.trap.as_deref(), Some("TRAP_OOM"));
    assert!(!fault.tainted);
    // At least 32 MiB of payload fits; retaining more than 64 MiB does not.
    assert!(fault.tick >= 16, "memory budget exhausted early: {fault:?}");
}

#[test]
fn restores_restart_budget_and_latch_and_resets_only_on_operator_or_sixty_seconds() {
    let f = Fixture::new();
    let seed = f.seed("seed", COUNTER, &[]);
    let now = Instant::now();
    let mut h = f.open("store", Some(seed), now);
    crash(&mut h, now);
    waiting(&mut h, now + FIRST - MS);
    drop(h);

    // Even the first scheduled restart must survive supervisor downtime.
    let now = now + 2 * HEALTHY;
    let mut h = f.open("store", None, now);
    assert_eq!(h.status(), ServiceStatus::Recovering);
    assert_eq!(h.pid(), None);
    let now = retry(&mut h, now, FIRST);
    crash(&mut h, now);
    waiting(&mut h, now + SECOND - MS);
    drop(h);

    // Time spent with no supervisor cannot reset the partially used budget.
    let now = now + 2 * HEALTHY;
    let mut h = f.open("store", None, now);
    assert_eq!(h.status(), ServiceStatus::Recovering);
    assert_eq!(h.pid(), None);
    let now = retry(&mut h, now, SECOND);
    crash(&mut h, now);
    let now = retry(&mut h, now, THIRD);
    crash(&mut h, now);
    assert_eq!(h.status(), ServiceStatus::CrashLoop);
    h.poll(|| now + 2 * HEALTHY).unwrap();
    assert_eq!(h.status(), ServiceStatus::CrashLoop);
    assert_eq!(h.pid(), None);
    drop(h);

    let now = now + 2 * HEALTHY;
    let mut h = f.open("store", None, now);
    assert_eq!(h.status(), ServiceStatus::CrashLoop);
    assert_eq!(h.pid(), None);
    h.poll(|| now + THIRD).unwrap();
    assert_eq!(h.status(), ServiceStatus::CrashLoop);
    assert_eq!(h.pid(), None);
    let now = now + THIRD;
    h.operator_restart(|| now).unwrap();
    assert_eq!(h.status(), ServiceStatus::Ready);
    crash(&mut h, now);
    let now = retry(&mut h, now, FIRST);

    let almost = now + HEALTHY - MS;
    h.poll(|| almost).unwrap();
    crash(&mut h, almost);
    let now = retry(&mut h, almost, SECOND);
    let healthy = now + HEALTHY;
    h.poll(|| healthy).unwrap();
    crash(&mut h, healthy);
    retry(&mut h, healthy, FIRST);
}

#[test]
fn a_stray_inheritable_descriptor_is_not_visible_to_the_host() {
    const STRAY: &str = "ZORN_MANAGED_HOST_TEST_STRAY_FD";
    if let Some(stray) = std::env::var_os(STRAY).map(PathBuf::from) {
        assert_eq!(fs::read_link("/proc/self/fd/9").unwrap(), stray);
        let f = Fixture::new();
        let seed = f.seed("seed", COUNTER, &[]);
        let h = f.open("store", Some(seed), Instant::now());
        assert_ne!(fs::read_link(format!("/proc/{}/fd/9", h.pid().unwrap())).ok(), Some(stray));
        return;
    }

    // Give only this test subprocess an inheritable descriptor.
    let dir = Scratch::new("managed-host-fd").unwrap();
    let stray = dir.0.join("stray");
    fs::File::create(&stray).unwrap();
    let out = Command::new("sh")
        .args(["-c", r#"exec 9<"$ZORN_MANAGED_HOST_TEST_STRAY_FD"; exec "$@""#, "fd-test"])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", "a_stray_inheritable_descriptor_is_not_visible_to_the_host"])
        .env(STRAY, stray.canonicalize().unwrap())
        .output().unwrap();
    assert!(out.status.success(), "{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
}

// ---------------------------------------------------------------------------------------------
// Private wire 3 (DESIGN.md §8.5.1 A87).

mod wire3 {
    use super::*;
    use zorn_cli::managed_host::NativeSeed;
    use zorn_cli::managed_transfer::{Artifact, Kind};
    use zorn_cli::managed_wire::{Receipt, SubmitParams, VerifyResult};
    use std::os::unix::fs::OpenOptionsExt;

    fn native_seed(f: &Fixture, name: &str, source: &str) -> NativeSeed {
        let seed = f.seed(name, source, &[]);
        let artifact = Artifact::of_file(&fs::File::open(&seed.binary).unwrap()).unwrap();
        let text = Artifact::of(source.as_bytes());
        let src = f.path(&format!("{name}.input.zorn"));
        fs::write(&src, source).unwrap();
        NativeSeed {
            source: std::sync::Arc::new(fs::File::open(src).unwrap()),
            identity: Identity { seed_source_length: Some(text.length), seed_source_hash: Some(text.sha256), ..seed.identity },
            native: std::sync::Arc::new(fs::File::open(&seed.binary).unwrap()),
            artifact,
        }
    }

    fn open3(f: &Fixture, root: &str, seed: Option<NativeSeed>, now: Instant) -> io::Result<ManagedHost> {
        settled(|| ManagedHost::open_wire3(&f.host, &f.path(root), &f.path("run"), CELL, seed.clone(), || now))
    }

    fn scratch_file(f: &Fixture, name: &str) -> fs::File {
        fs::OpenOptions::new().read(true).write(true).create_new(true).mode(0o600).open(f.path(name)).unwrap()
    }

    fn ledger_ops(f: &Fixture, root: &str) -> Vec<String> {
        fs::read_to_string(f.path(&format!("{root}/control/ledger.ndjson"))).unwrap().lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap()[1]["op"].as_str().unwrap().to_owned()).collect()
    }

    /// Build the candidate with the legacy worker and return its native object and checked facts.
    fn candidate(f: &Fixture, name: &str, base: &zorn_cli::managed_wire::SourceResult, patch: &str) -> (PathBuf, Artifact, VerifyResult) {
        let (built, bundle) = f.worker(name, json!({
            "kind":"patch", "base_source":base.text, "base_ir_hash":base.ir_hash,
            "granted":[], "source":patch, "build":true,
        }));
        let manifest: Value = serde_json::from_slice(&fs::read(bundle.join("manifest.json")).unwrap()).unwrap();
        let binary = bundle.join(manifest["binary"].as_str().unwrap());
        let artifact = Artifact::of_file(&fs::File::open(&binary).unwrap()).unwrap();
        let checked = VerifyResult { ir_hash: built["ir_hash"].as_str().unwrap().parse().unwrap(), added_caps: vec![] };
        (binary, artifact, checked)
    }

    #[test]
    fn bootstraps_a_marked_store_streams_pinned_source_and_patches_prepared_code() {
        let f = Fixture::new();
        f.private_dir("store");
        let seed = native_seed(&f, "seed", COUNTER);
        let hash = seed.identity.seed_hash.clone();
        let now = Instant::now();
        let mut h = open3(&f, "store", Some(seed), now).unwrap();
        assert_eq!(h.status(), ServiceStatus::Ready);
        assert!(h.wire3_ready(true));
        assert!(!h.wire3_ready(false), "public wire 3 without a negotiated startup worker");
        let ops = ledger_ops(&f, "store");
        assert_eq!(&ops[..2], ["transfer_contract", "operator_bootstrap"], "marker must precede the identity");
        assert!(h.ledger().transfer_contract());

        // Wire 2 inline source through the wire 3 backend, then the pinned stream.
        let base = h.source().unwrap();
        assert_eq!(base.ir_hash, hash);
        assert!(base.text.contains("fn counter.step"));
        let pin = h.source_open().unwrap().unwrap();
        assert_eq!((pin.commit_id, &pin.ir_hash, pin.granted.as_slice()), (base.commit_id, &hash, &[][..]));
        assert_eq!(pin.artifact, Artifact::of(base.text.as_bytes()));

        // Checkpoints never name the private file on wire 3.
        assert_eq!(h.checkpoint().unwrap().unwrap_err().code, "E_UNKNOWN_METHOD");
        assert!(h.checkpoint_brief().unwrap().unwrap().bytes > 0);

        // Prepare, record and dispatch one grant-free patch.
        let patch = include_str!("fixtures/patch_step3.zorn").replace("{{ir_hash}}", base.ir_hash.as_str());
        let (binary, artifact, checked) = candidate(&f, "patch", &base, &patch);
        let proposal = SubmitParams { base_commit: base.commit_id, base_ir_hash: base.ir_hash.clone(),
            source: patch, nonce: "b".repeat(32).parse().unwrap() };
        let id = proposal.proposal_id(CELL);
        let code = h.prepare_code(&fs::File::open(&binary).unwrap(), &artifact).unwrap().unwrap();
        assert!(matches!(h.ledger().submit(&proposal, checked.clone()).unwrap(),
            zorn_cli::managed_ledger::Publication::Recorded(Receipt::Dispatching { .. })));
        let done = h.patch_prepared(&code, &id, base.commit_id, &base.ir_hash, &checked.ir_hash, &[]).unwrap().unwrap();
        assert!(done.commit_id > base.commit_id && done.new_gen > done.old_gen);
        h.ledger().finish(Receipt::Committed { proposal_id: id.clone(), commit_id: done.commit_id, generation: done.new_gen }).unwrap();
        let head = h.source().unwrap();
        assert_eq!((head.commit_id, &head.ir_hash), (done.commit_id, &checked.ir_hash));

        // The pin taken before the patch still serves the old generation's exact bytes.
        let old = scratch_file(&f, "old.zorn");
        h.receive(&pin.transfer_id, &pin.artifact, Kind::Text, &old).unwrap().unwrap();
        assert_eq!(fs::read_to_string(f.path("old.zorn")).unwrap(), base.text);
        h.transfer_close(&pin.transfer_id).unwrap();
        h.transfer_close(&pin.transfer_id).unwrap();
        let gone = scratch_file(&f, "gone.zorn");
        let e = h.receive(&pin.transfer_id, &pin.artifact, Kind::Text, &gone).unwrap().unwrap_err();
        assert_eq!((e.code.as_str(), &e.details["reason"]), ("E_TRANSFER_STATE", &json!("unknown_transfer")));

        // A stale base, even with the current IR hash, never runs candidate code.
        let again = h.prepare_code(&fs::File::open(&binary).unwrap(), &artifact).unwrap().unwrap();
        let stale = h.patch_prepared(&again, &"c".repeat(64).parse().unwrap(), base.commit_id, &head.ir_hash,
            &checked.ir_hash, &[]).unwrap().unwrap_err();
        assert_eq!(stale.code, "E_PATCH_STALE_BASE");
        assert_eq!(stale.details["commit_id"], json!(head.commit_id));
        assert_eq!(h.source().unwrap(), head);

        // A fresh daemon reopens the marked store; a replacement host negotiates again.
        let pid = h.pid().unwrap();
        drop(h);
        reaped(pid);
        let mut h = open3(&f, "store", None, now).unwrap();
        assert!(h.wire3_ready(true));
        assert_eq!(h.source().unwrap(), head);
        assert_eq!(ledger_ops(&f, "store").iter().filter(|op| *op == "transfer_contract").count(), 1);
        crash(&mut h, now);
        retry(&mut h, now, FIRST);
        assert!(h.wire3_ready(true));
        assert_eq!(h.source().unwrap(), head);
    }

    #[test]
    fn upgrades_a_legacy_store_only_after_reconciliation() {
        let f = Fixture::new();
        let now = Instant::now();
        let h = f.open("store", Some(f.seed("seed", COUNTER, &[])), now);
        let pid = h.pid().unwrap();
        drop(h);
        reaped(pid);
        assert!(!ledger_ops(&f, "store").contains(&"transfer_contract".to_owned()));
        let mut h = open3(&f, "store", None, now).unwrap();
        assert!(h.wire3_ready(true));
        let ops = ledger_ops(&f, "store");
        assert_eq!(ops[0], "operator_bootstrap", "an upgraded store keeps its legacy identity first");
        let marker = ops.iter().position(|op| op == "transfer_contract").expect("synced marker");
        assert!(ops.iter().position(|op| op == "supervisor_root").unwrap() < marker);
        assert!(h.source().unwrap().text.contains("fn counter.step"));
        let pid = h.pid().unwrap();
        drop(h);
        reaped(pid);
        // The marker is sticky; upgraded readers still serve the store.
        let mut legacy = f.open("store", None, now);
        assert!(legacy.ledger().transfer_contract());
        assert_eq!(legacy.status(), ServiceStatus::Ready);
    }

    #[test]
    fn a_host_that_cannot_negotiate_wire3_fails_startup_without_a_root() {
        let f = Fixture::new();
        f.private_dir("store");
        let fake = f.path("legacy-host");
        // A peer that predates wire 3 answers negotiate with E_UNKNOWN_METHOD.
        fs::write(&fake, "#!/bin/sh\nfd=$2\nread -r line <&$fd\nprintf '%s\\n' '{\"v\":2,\"id\":\"n\",\"ok\":false,\"error\":{\"code\":\"E_UNKNOWN_METHOD\",\"message\":\"unknown method\",\"details\":{}}}' >&$fd\nread -r line <&$fd\n").unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
        let seed = native_seed(&f, "seed", COUNTER);
        let e = settled(|| ManagedHost::open_wire3(&fake, &f.path("store"), &f.path("run"), CELL, Some(seed.clone()), Instant::now))
            .err().expect("an incompatible host was accepted");
        assert_eq!(e.kind(), io::ErrorKind::Unsupported, "{e}");
        assert!(!f.path("store/cell/journal.ndjson").exists(), "a root was published without wire 3");
    }

    /// The release sandbox, or `None` only when its absence is explicitly acknowledged.
    fn sandbox() -> Option<zorn_cli::managed_build::Profile> {
        let p = zorn_cli::managed_build::Profile::system("/usr/bin/bwrap", env!("CARGO_BIN_EXE_zorn-build-job"),
            env!("CARGO_BIN_EXE_zorn-build-worker"));
        match zorn_cli::managed_build::probe_wire3(&p, &[]) {
            Ok(()) => Some(p),
            Err(r) if std::env::var("ZORN_MANAGED_SANDBOX_UNAVAILABLE").as_deref() == Ok("acknowledged") => {
                eprintln!("UNAVAILABLE (deployment prerequisite, not an isolation pass): {}", r.failure.message);
                None
            }
            Err(r) => panic!("managed build sandbox unavailable: {} {}", r.failure.message, r.failure.details),
        }
    }

    #[test]
    fn seeds_and_patches_only_through_negotiated_private_peers() {
        use zorn_cli::managed_build::{JobInput, run_wire3};
        use zorn_cli::managed_transfer::stage_local;
        let Some(mut profile) = sandbox() else { return };
        // Use the daemon's wire 3 job deadline for this large build. The separate
        // managed_build tests exercise deadline enforcement with short budgets.
        profile.limits.wall = Duration::from_secs(60);
        let f = Fixture::new();
        f.private_dir("store");
        let staging = f.private_dir("staging");
        // Large retained trivia: the seed's bytes exceed the former 1 MiB inline ceiling.
        let large = format!("{COUNTER}\n// {}\n", "trivia ".repeat(160_000));
        assert!(large.len() > zorn_cli::managed_wire::SOURCE_LIMIT);
        fs::write(f.path("initial.zorn"), &large).unwrap();
        let (seed_file, seed_artifact) = stage_local(&f.path("initial.zorn"), &staging.join("seed"), 64 << 20).unwrap();
        let built = run_wire3(&profile, JobInput::Seed { seed: (&seed_file, &seed_artifact) }, &[], Some(&staging), &[])
            .unwrap_or_else(|r| panic!("{:?}", r.failure));
        assert_eq!(built.checked.cell, CELL);
        assert!(built.checked.added_caps.is_empty());
        let (native, artifact) = built.native.expect("built seed");
        let seed = NativeSeed {
            identity: Identity { cell: CELL.into(), seed_hash: built.checked.ir_hash.clone(), seed_grants: vec![],
                seed_source_length: Some(seed_artifact.length), seed_source_hash: Some(seed_artifact.sha256.clone()) },
            source: std::sync::Arc::new(seed_file),
            native: std::sync::Arc::new(native),
            artifact,
        };
        let now = Instant::now();
        let mut h = open3(&f, "store", Some(seed), now).unwrap();
        assert!(h.wire3_ready(true));

        // Wire 2 inline source refuses the large program; the pinned stream serves it whole.
        assert_eq!(h.source().unwrap_err().kind(), io::ErrorKind::FileTooLarge);
        let pin = h.source_open().unwrap().unwrap();
        assert!(pin.artifact.length > zorn_cli::managed_wire::SOURCE_LIMIT as u64);
        let base = scratch_file(&f, "base.zorn");
        h.receive(&pin.transfer_id, &pin.artifact, Kind::Text, &base).unwrap().unwrap();
        h.transfer_close(&pin.transfer_id).unwrap();

        let patch = include_str!("fixtures/patch_step3.zorn").replace("{{ir_hash}}", pin.ir_hash.as_str());
        fs::write(f.path("patch.zorn"), &patch).unwrap();
        let (patch_file, patch_artifact) = stage_local(&f.path("patch.zorn"), &staging.join("patch"), 1 << 20).unwrap();
        let built = run_wire3(&profile, JobInput::Patch { base: (&base, &pin.artifact), base_commit: pin.commit_id,
            base_ir_hash: &pin.ir_hash, patch: (&patch_file, &patch_artifact) }, &pin.granted, Some(&staging), &[])
            .unwrap_or_else(|r| panic!("{:?}", r.failure));
        let (native, artifact) = built.native.expect("built candidate");
        let code = h.prepare_code(&native, &artifact).unwrap().unwrap();
        let proposal = SubmitParams { base_commit: pin.commit_id, base_ir_hash: pin.ir_hash.clone(), source: patch,
            nonce: "d".repeat(32).parse().unwrap() };
        let id = proposal.proposal_id(CELL);
        let checked = VerifyResult { ir_hash: built.checked.ir_hash.clone(), added_caps: built.checked.added_caps.clone() };
        h.ledger().submit(&proposal, checked.clone()).unwrap();
        let done = h.patch_prepared(&code, &id, pin.commit_id, &pin.ir_hash, &checked.ir_hash, &[]).unwrap().unwrap();
        h.ledger().finish(Receipt::Committed { proposal_id: id, commit_id: done.commit_id, generation: done.new_gen }).unwrap();
        let after = h.source_open().unwrap().unwrap();
        assert_eq!((after.commit_id, &after.ir_hash), (done.commit_id, &checked.ir_hash));
        h.transfer_close(&after.transfer_id).unwrap();
        // The intent recorded after the marker carries its exact source length.
        let ledger = fs::read_to_string(f.path("store/control/ledger.ndjson")).unwrap();
        assert!(ledger.contains(&format!("\"source_length\":{}", patch_artifact.length)));
    }
}
