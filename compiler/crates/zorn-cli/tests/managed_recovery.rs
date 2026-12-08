//! Production-process counterparts to `tests/model/managed/traces.json` (DESIGN §8.5.1).
//! Live sync cuts exercise publication order. Reopening selected surviving journal prefixes
//! exercises both persistence outcomes; neither test simulates physical power loss.
#![cfg(target_os = "linux")]

#[path = "support/managed.rs"]
#[allow(dead_code)]
mod managed;

use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::net::Shutdown;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use managed::*;
use serde_json::{Value, json};

const CELL: &str = "counter";
const STORE: &str = "store";
const RUN: &str = "run";
const COUNTER: &str = include_str!("fixtures/counter.zorn");
const REPAIR: &str = "patch counter base #{{ir_hash}} {
    migrate CounterState#{{type_hash:CounterState}} -> CounterState (old) {
        return CounterState { count: old.count + 1, ..old };
    }
}
";
const GRANT: &str = "patch counter base #{{ir_hash}} {
    extern \"C\" fn zorn_log_i64(v: i64) caps [log] -> void;
    caps: [log];

    migrate CounterState#{{type_hash:CounterState}} -> CounterState (old) {
        return CounterState { count: old.count + 10, ..old };
    }

    fn counter.step(inout s: CounterState, dt: f64) caps [log] -> void {
        zorn_log_i64(s.count);
    }
}
";

fn bootstrap(f: &Fixture) -> Daemon {
    // Ticks don't change count: projections distinguish restored state from a replayed migration.
    let source = COUNTER.replace("count: 0", "count: 41")
        .replace("s.count = s.count + s.step_size;", "s.count = s.count + 0;");
    let seed = f.write("counter.zorn", &source);
    start(f, CELL, STORE, RUN, &["--initial", seed.to_str().unwrap()])
}

fn reopen(f: &Fixture) -> Daemon {
    start(f, CELL, STORE, RUN, &[])
}

fn eventually<T>(what: &str, mut observe: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(value) = observe() { return value; }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

fn ready(d: &mut Daemon) -> Value {
    eventually("a ready host", || {
        let info = d.inspect();
        assert_ne!(info["status"], "crash_loop", "{info}");
        (info["status"] == "ready").then_some(info)
    })
}

fn replace(path: &Path, bytes: &[u8]) {
    let mut file = OpenOptions::new().write(true).truncate(true).create(true).mode(0o600).open(path).unwrap();
    file.write_all(bytes).unwrap();
    file.sync_all().unwrap();
}

fn before_row(bytes: &[u8], mut matches: impl FnMut(&Value) -> bool) -> &[u8] {
    let mut at = 0;
    for row in bytes.split_inclusive(|&b| b == b'\n') {
        if matches(&serde_json::from_slice(row).unwrap()) { return &bytes[..at]; }
        at += row.len();
    }
    panic!("cut row not found");
}

struct Snapshot {
    ledger: Vec<u8>,
    journal: Vec<u8>,
    commit: Value,
    checkpoint: Vec<u8>,
}

impl Snapshot {
    fn capture(f: &Fixture) -> Self {
        let journal = f.journal(STORE);
        let commit = records(&journal).into_iter().rev().find(|r| r["type"] == "commit").unwrap();
        let checkpoint = fs::read(Self::checkpoint_path(f, &commit)).unwrap();
        Self { ledger: f.ledger(STORE), journal, commit, checkpoint }
    }

    fn checkpoint_path(f: &Fixture, commit: &Value) -> PathBuf {
        f.path(&format!("{STORE}/cell/checkpoints/{}.zornstate", commit["seq"].as_u64().unwrap()))
    }

    fn install(&self, f: &Fixture, ledger: &[u8], journal: &[u8]) {
        // A successful patch can prune the older checkpoint. Put back the bytes a crash
        // at the selected prefix would have left. Orphan candidate artifacts are harmless.
        replace(&Self::checkpoint_path(f, &self.commit), &self.checkpoint);
        replace(&f.path(&format!("{STORE}/control/ledger.ndjson")), ledger);
        replace(&f.path(&format!("{STORE}/cell/journal.ndjson")), journal);
    }

    fn before_terminal(&self) -> &[u8] {
        // Use the last terminal record (there may be earlier committed proposals).
        let terminal = self.ledger.strip_suffix(b"\n").unwrap().iter().rposition(|&b| b == b'\n').unwrap() + 1;
        let row: Value = serde_json::from_slice(&self.ledger[terminal..]).unwrap();
        assert_eq!(row[1]["op"], "supervisor_finish", "{row}");
        &self.ledger[..terminal]
    }
}

fn check_twice(f: &Fixture, trace: &str, params: &Value, status: &str, expected: &Snapshot, count: i64) {
    let id = proposal_id(params, CELL);
    let query = json!({"proposal_id": id});
    let surviving = f.journal(STORE);
    let complete = surviving.iter().rposition(|&b| b == b'\n').unwrap() + 1;
    let mut previous = None;
    for _ in 0..2 {
        let mut d = reopen(f);
        let info = ready(&mut d);
        let commit = &expected.commit;
        assert_eq!(info["commit_id"], commit["seq"], "{trace}: {info}");
        assert_eq!(info["ir_hash"], commit["ir_hash"], "{trace}: {info}");
        assert_eq!(info["granted"], commit["grants"], "{trace}: {info}");
        assert_eq!(info["restored_tick"], commit["tick"], "{trace}: {info}");
        assert_eq!(info["skipped_exec"], json!([]), "{trace}: {info}");
        assert_eq!(d.count(), count, "{trace}: restored checkpoint");
        let journal = f.journal(STORE);
        assert_eq!(journal, surviving[..complete], "{trace}: recovery replayed work or left a torn tail");
        let ledger = f.ledger(STORE);
        let lookup = d.agent("proposal", query.clone());
        if status == "unknown" {
            assert_eq!(error_code(&lookup), "E_BAD_REQUEST", "{trace}: {lookup}");
            assert_eq!(lookup["error"]["details"]["reason"], "unknown_proposal", "{trace}: {lookup}");
        } else {
            assert_eq!(lookup["ok"], true, "{trace}: {lookup}");
            let receipt = &lookup["result"];
            assert_eq!(receipt["status"], status, "{trace}: {receipt}");
            assert_eq!(receipt["proposal_id"], id, "{trace}: {receipt}");
            if status == "committed" {
                assert_eq!(receipt["commit_id"], commit["seq"], "{trace}: {receipt}");
                assert_eq!(receipt["generation"], commit["gen"], "{trace}: {receipt}");
                let mut stale = params.clone();
                stale["nonce"] = json!("0".repeat(32));
                assert_eq!(error_code(&d.agent("submit", stale)), "E_PATCH_STALE_BASE", "{trace}");
            }
            if status == "not_committed" {
                assert!(receipt["error"]["code"].is_string(), "{trace}: {receipt}");
                let approved = d.operator("approve", query.clone());
                assert_eq!(&approved["result"], receipt, "{trace}: repeat approval changed the outcome");
            }
            assert_eq!(&d.ok("submit", params.clone()), receipt, "{trace}: same ID changed outcome");
        }
        let note = format!("managed:{id}");
        let n = records(&journal).iter().filter(|r| r["type"] == "commit" && r["note"] == note).count();
        assert_eq!(n, if status == "committed" { 1 } else { 0 }, "{trace}: host-authored commits for ID");
        let terminal = records(&ledger).iter().filter(|r| r[1]["op"] == "supervisor_finish" && r[1]["receipt"]["proposal_id"] == id).count();
        assert_eq!(terminal, if matches!(status, "committed" | "not_committed") { 1 } else { 0 }, "{trace}: durable terminal records for ID");
        assert_eq!(d.count(), count, "{trace}: same ID replayed a migration");
        assert_eq!(f.ledger(STORE), ledger, "{trace}: a retry wrote the ledger");
        assert_eq!(f.journal(STORE), journal, "{trace}: a retry wrote the host journal");
        let outcome = if status == "unknown" { &lookup["error"] } else { &lookup["result"] };
        if let Some((old_outcome, old_ledger)) = &previous {
            assert_eq!((outcome, &ledger), (old_outcome, old_ledger), "{trace}: second reopen changed the receipt or appended it again");
        }
        previous = Some((outcome.clone(), ledger));
        d.stop();
    }
}

#[test]
fn same_ir_repair_is_reconciled_at_each_surviving_sync_prefix() {
    if !sandbox() { return; }
    let mut f = Fixture::new();
    let mut d = bootstrap(&f);
    let before = Snapshot::capture(&f);
    let params = d.proposal(&mut f, REPAIR);
    let id = proposal_id(&params, CELL);

    // committed-reply-lost: discard agent replies on the real transport. A repeat operator
    // decision for this grant-free ID is read-only and proves terminal publication finished.
    d.agent.get_ref().shutdown(Shutdown::Read).unwrap();
    d.agent.get_mut().write_all(&frame("lost", "submit", &params)).unwrap();
    let published = eventually("the lost submission's terminal receipt", || {
        let reply = d.operator("approve", json!({"proposal_id": id}));
        (reply["result"]["status"] == "committed").then(|| reply["result"].clone())
    });
    let after = Snapshot::capture(&f);
    assert_eq!(after.commit["ir_hash"], before.commit["ir_hash"], "A→A must keep the program hash");
    assert_eq!(after.commit["parent"], before.commit["seq"]);
    assert_eq!(after.commit["migrated"], true);
    assert_eq!(after.commit["seq"], published["commit_id"]);
    let daemon = daemon_pid(&d);
    let writer = host_pid(daemon).unwrap();
    kill(daemon);
    drop(d);
    eventually("parent-death shutdown of the native writer", || {
        let Ok(status) = fs::read_to_string(format!("/proc/{writer}/status")) else { return Some(()); };
        status.lines().any(|line| line.starts_with("State:\tZ")).then_some(())
    });

    let dispatch = after.before_terminal();
    let host_reserve = before_row(&after.journal, |r| r["seq"] == after.commit["seq"]);
    assert!(host_reserve.len() > before.journal.len(), "the host reserved a generation before writing its commit");
    let host_torn = &after.journal[..host_reserve.len() + (after.journal.len() - host_reserve.len()) / 2];
    let terminal_torn = &after.ledger[..dispatch.len() + (after.ledger.len() - dispatch.len()) / 2];
    for (trace, ledger, journal, status, head, count) in [
        ("before dispatch sync: append lost", before.ledger.as_slice(), before.journal.as_slice(), "unknown", &before, 41),
        ("dispatch synced before send (also unsynced append kept)", dispatch, before.journal.as_slice(), "not_committed", &before, 41),
        ("host-commit-tail-dropped", dispatch, host_reserve, "not_committed", &before, 41),
        ("torn host commit append", dispatch, host_torn, "not_committed", &before, 41),
        ("host-commit-tail-kept / host synced before acknowledgement", dispatch, after.journal.as_slice(), "committed", &after, 42),
        ("host acknowledged before terminal sync / crash-during-reconcile", terminal_torn, after.journal.as_slice(), "committed", &after, 42),
        ("terminal append kept / terminal synced before lost reply", after.ledger.as_slice(), after.journal.as_slice(), "committed", &after, 42),
    ] {
        head.install(&f, ledger, journal);
        check_twice(&f, trace, &params, status, head, count);
    }

    // In contrast to an unterminated tail, a complete but malformed host record is not absence.
    let corrupt_host = [host_reserve, b"{\"type\":\"commit\"}\n"].concat();
    before.install(&f, dispatch, &corrupt_host);
    for _ in 0..2 {
        let mut d = reopen(&f);
        assert_eq!(d.inspect()["status"], "recovering");
        let lookup = d.ok("proposal", json!({"proposal_id": id}));
        assert_eq!(lookup["status"], "dispatching", "corruption was classified as an outcome: {lookup}");
        let mut fresh = params.clone();
        fresh["nonce"] = json!(f.nonce());
        assert_eq!(error_code(&d.agent("submit", fresh)), "E_CELL_BUSY");
        assert_eq!(error_code(&d.operator("checkpoint", json!({}))), "E_CELL_BUSY");
        assert_eq!(f.journal(STORE), corrupt_host, "recovery altered corrupt host evidence");
        d.stop();
    }

    // A corrupt complete control row likewise cannot be truncated as a torn write.
    let mut corrupt_ledger = after.ledger.clone();
    let check_digit = corrupt_ledger.len() - 4;
    corrupt_ledger[check_digit] = if corrupt_ledger[check_digit] == b'0' { b'1' } else { b'0' };
    after.install(&f, &corrupt_ledger, &after.journal);
    let (error, code) = launch(&f, CELL, STORE, RUN, &[]).err().expect("corrupt control ledger must refuse startup");
    assert_eq!((error["error"]["code"].as_str(), code), (Some("E_STORE_CORRUPT"), 4), "{error}");
    assert_eq!(f.ledger(STORE), corrupt_ledger);
}

#[test]
fn missing_live_proposal_source_reports_corruption() {
    if !sandbox() { return; }
    let mut f = Fixture::new();
    let mut d = bootstrap(&f);
    let params = d.proposal(&mut f, GRANT);
    let receipt = d.ok("submit", params);
    assert_eq!(receipt["status"], "pending");
    let target = json!({"proposal_id": receipt["proposal_id"]});
    let ledger = f.ledger(STORE);
    let object = fs::read_dir(f.path(&format!("{STORE}/control/objects"))).unwrap().next().unwrap().unwrap().path();
    fs::remove_file(object).unwrap();
    let review = d.operator("review", target.clone());
    assert_eq!(error_code(&review), "E_STORE_CORRUPT", "{review}");
    let approval = d.operator("approve", target);
    assert_eq!(error_code(&approval), "E_CELL_BUSY", "{approval}");
    assert_eq!(f.ledger(STORE), ledger);
    d.stop();
    let (error, code) = launch(&f, CELL, STORE, RUN, &[]).err().expect("a referenced source is missing");
    assert_eq!((error["error"]["code"].as_str(), code), (Some("E_STORE_CORRUPT"), 4), "{error}");
}

#[test]
fn a_b_a_reconciles_the_transition_not_the_repeated_hash() {
    if !sandbox() { return; }
    let mut f = Fixture::new();
    let mut d = bootstrap(&f);
    let a = d.inspect()["ir_hash"].clone();
    let change_step = |step: &str| REPAIR.replace("\n}\n", &format!("\n    fn counter.step(inout s: CounterState, dt: f64) -> void {{\n        {step}\n    }}\n}}\n"));
    let advance = d.proposal(&mut f, &change_step("s.step_size = 2;"));
    let b = d.ok("submit", advance);
    assert_eq!(b["status"], "committed", "{b}");
    assert_ne!(d.inspect()["ir_hash"], a);
    let revert = d.proposal(&mut f, &change_step("s.count = s.count + 0;"));
    let receipt = d.ok("submit", revert.clone());
    let head = Snapshot::capture(&f);
    assert_eq!(head.commit["ir_hash"], a, "A→B→A must really return to A");
    assert_eq!(head.commit["parent"], b["commit_id"], "the new A must descend from B");
    assert_eq!(receipt["commit_id"], head.commit["seq"]);
    d.stop();

    // Lost terminal record after the second migration. Neither the root A nor B is the receipt.
    head.install(&f, head.before_terminal(), &head.journal);
    check_twice(&f, "A→B→A, lost terminal", &revert, "committed", &head, 43);
}

#[test]
fn only_the_exact_surviving_approval_can_recover_a_grant() {
    if !sandbox() { return; }
    let mut f = Fixture::new();
    let mut d = bootstrap(&f);
    let params = d.proposal(&mut f, GRANT);
    let id = proposal_id(&params, CELL);
    let query = json!({"proposal_id": id});
    let pending = d.ok("submit", params.clone());
    assert_eq!(pending["status"], "pending");
    let before = Snapshot::capture(&f);
    let approved = d.operator("approve", query.clone());
    assert_eq!(approved["result"]["status"], "committed", "{approved}");
    let after = Snapshot::capture(&f);
    assert_eq!(after.commit["grants"], json!(["log"]));
    assert_eq!(after.commit["migrated"], true);
    d.stop();

    // approval-tail-dropped: losing the combined approve+dispatch record preserves pending.
    before.install(&f, &before.ledger, &before.journal);
    check_twice(&f, "approval-tail-dropped", &params, "pending", &before, 41);
    // approval-tail-kept: a surviving approval with no commit cannot dispatch again.
    before.install(&f, after.before_terminal(), &before.journal);
    check_twice(&f, "approval-tail-kept", &params, "not_committed", &before, 41);
    // Host sync with a grant but no synced terminal. Repeat approval returns the same receipt.
    after.install(&f, after.before_terminal(), &after.journal);
    check_twice(&f, "grant committed before terminal sync", &params, "committed", &after, 51);
    let mut d = reopen(&f);
    assert_eq!(d.operator("approve", query.clone())["result"], approved["result"]);
    let review = d.operator("review", query);
    assert_eq!(review["result"]["decision"], "approved", "{review}");
    assert_eq!(review["result"]["added_caps"], json!(["log"]));
    assert_eq!(review["result"]["source"], params["source"]);
    assert_eq!(d.count(), 51);
    d.stop();
}

fn daemon_pid(d: &Daemon) -> libc::pid_t {
    let stream = d.operator_stream();
    let mut creds = std::mem::MaybeUninit::<libc::ucred>::uninit();
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // Unlike the pre-created agent socketpair, the operator listener was created by zornd.
    let result = unsafe { libc::getsockopt(stream.get_ref().as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, creds.as_mut_ptr().cast(), &mut len) };
    assert_eq!(result, 0, "{}", std::io::Error::last_os_error());
    assert_eq!(len as usize, std::mem::size_of::<libc::ucred>());
    let pid = unsafe { creds.assume_init() }.pid;
    assert!(pid > 1 && pid as u32 != std::process::id());
    pid
}

fn host_pid(daemon: libc::pid_t) -> Option<libc::pid_t> {
    let children = fs::read_to_string(format!("/proc/{daemon}/task/{daemon}/children")).unwrap();
    children.split_whitespace().next().map(|pid| pid.parse().unwrap())
}

fn kill(pid: libc::pid_t) {
    assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0, "{}", std::io::Error::last_os_error());
}

struct OldWriter(Child);

impl Drop for OldWriter {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn old_writer(f: &Fixture, binary: &Path) -> (OldWriter, BufReader<UnixStream>) {
    let (control, child_fd) = UnixStream::pair().unwrap();
    let (ready, stdout) = UnixStream::pair().unwrap();
    let timeout = Some(Duration::from_secs(10));
    ready.set_read_timeout(timeout).unwrap();
    control.set_read_timeout(timeout).unwrap();
    control.set_write_timeout(timeout).unwrap();
    let fd = child_fd.as_raw_fd();
    let mut cmd = Command::new(binary);
    cmd.args(["--control-fd", &fd.to_string(), "--restore", "--expect-cell", CELL, "--grant", "", "--paused"])
        .arg("--store").arg(f.path(&format!("{STORE}/cell")))
        .arg("--socket-dir").arg(f.path(RUN))
        .stdin(Stdio::null()).stdout(Stdio::from(OwnedFd::from(stdout)));
    unsafe {
        cmd.pre_exec(move || {
            if libc::fcntl(fd, libc::F_SETFD, 0) < 0 { return Err(std::io::Error::last_os_error()); }
            Ok(())
        });
    }
    let writer = OldWriter(cmd.spawn().unwrap());
    drop(cmd);
    drop(child_fd);
    let mut line = String::new();
    BufReader::new(ready).read_line(&mut line).unwrap();
    let report: Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("native writer ready line {line:?}: {e}"));
    assert_eq!(report["ready"], true, "{report}");
    assert_eq!(report["pid"], writer.0.id(), "{report}");
    assert!(report.get("socket").is_none(), "{report}");
    (writer, BufReader::new(control))
}

#[test]
fn a_still_live_native_writer_can_commit_before_absence_is_classified() {
    if !sandbox() { return; }
    let mut f = Fixture::new();
    let mut d = bootstrap(&f);
    let pid = host_pid(daemon_pid(&d)).unwrap();
    let binary = fs::read_link(format!("/proc/{pid}/exe")).unwrap();
    let before = Snapshot::capture(&f);
    let params = d.proposal(&mut f, REPAIR);
    let id = proposal_id(&params, CELL);
    let query = json!({"proposal_id": id});
    assert_eq!(d.ok("submit", params.clone())["status"], "committed");
    let after = Snapshot::capture(&f);
    d.stop();

    // old-host-commits-after-daemon-crash: the production daemon normally kills its child on
    // parent death. Hold the same cell lock with a separate real private v1 host to force the
    // race deterministically. This models the in-flight send, not a second supervisor send.
    before.install(&f, after.before_terminal(), &before.journal);
    let (writer, mut io) = old_writer(&f, &binary);
    let mut d = reopen(&f);
    assert_eq!(d.inspect()["status"], "recovering");
    assert_eq!(d.ok("proposal", query.clone())["status"], "dispatching");
    let mut fresh = params.clone();
    fresh["nonce"] = json!(f.nonce());
    assert_eq!(error_code(&d.agent("submit", fresh)), "E_CELL_BUSY");

    let artifact = f.path(&format!("{STORE}/cell/artifacts/{}/cell.so", after.commit["artifact"].as_str().unwrap()));
    let note = format!("managed:{id}");
    writeln!(io.get_mut(), "{}", json!({"v": 1, "id": 1, "method": "patch", "params": {
        "so_path": artifact, "ir_hash": after.commit["ir_hash"], "base_ir_hash": before.commit["ir_hash"],
        "probation_ticks": 1, "deadline_ms": 200, "snapshot": "full", "grant": [], "note": note
    }})).unwrap();
    let mut line = String::new();
    io.read_line(&mut line).unwrap();
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["ok"], true, "real old writer failed to commit: {reply}");
    assert_eq!(d.ok("proposal", query.clone())["status"], "dispatching", "evidence must be reopened exclusively");
    drop(writer);

    let info = ready(&mut d);
    let head = Snapshot::capture(&f);
    assert_eq!(head.commit["note"], note);
    assert_eq!(d.ok("proposal", query)["commit_id"], head.commit["seq"]);
    assert_eq!(info["commit_id"], head.commit["seq"]);
    assert_eq!(d.count(), 42);
    // Reset the real retry budget before the two reopen assertions; the next test covers its persistence.
    assert_eq!(d.operator("restart", json!({}))["result"]["status"], "ready");
    d.stop();
    check_twice(&f, "old host committed before exclusive reopen", &params, "committed", &head, 42);
}

#[test]
fn real_host_exits_latch_across_daemons_until_operator_restart() {
    if !sandbox() { return; }
    let mut f = Fixture::new();
    let mut d = bootstrap(&f);
    let repair = d.proposal(&mut f, REPAIR);
    let committed = d.ok("submit", repair.clone());
    assert_eq!(committed["status"], "committed");
    let grant = d.proposal(&mut f, GRANT);
    let pending = d.ok("submit", grant.clone());
    assert_eq!(pending["status"], "pending");
    let query = json!({"proposal_id": pending["proposal_id"]});
    let head = Snapshot::capture(&f);
    let daemon = daemon_pid(&d);

    // Lifecycle counterpart of managed_host's synthetic-clock backoff test: kill each of the
    // three real replacement writers before the 60 s reset, then reopen the real daemon latched.
    let mut last = None;
    for _ in 0..4 {
        let pid = eventually("the next native child", || {
            host_pid(daemon).filter(|pid| Some(*pid) != last && d.inspect()["status"] == "ready")
        });
        kill(pid);
        last = Some(pid);
    }
    eventually("the crash-loop latch", || (d.inspect()["status"] == "crash_loop").then_some(()));
    let ledger = records(&f.ledger(STORE));
    assert_eq!(ledger.iter().filter(|r| r[1]["op"] == "restart" && r[1]["event"] == "attempt").count(), 3);
    assert!(ledger.iter().any(|r| r[1]["event"] == "latch"));
    d.stop();

    let mut d = reopen(&f);
    assert_eq!(d.inspect()["status"], "crash_loop");
    assert_eq!(host_pid(daemon_pid(&d)), None, "a latched daemon launched a writer");
    assert_eq!(d.ok("proposal", query.clone()), pending);
    assert_eq!(d.ok("submit", repair), committed);
    let review = d.operator("review", query.clone());
    assert_eq!(review["result"]["decision"], "pending", "{review}");
    assert_eq!(error_code(&d.operator("approve", query.clone())), "E_CELL_BUSY");
    assert_eq!(error_code(&d.agent("state", json!({}))), "E_CELL_BUSY");
    let restarted = d.operator("restart", json!({}));
    assert_eq!(restarted["result"]["status"], "ready", "{restarted}");
    let info = d.inspect();
    assert_eq!(info["commit_id"], committed["commit_id"]);
    assert_eq!(info["restored_tick"], head.commit["tick"]);
    assert_eq!(info["granted"], json!([]));
    assert_eq!(d.count(), 42);
    assert_eq!(d.ok("proposal", query), pending, "restart is not approval");
    d.stop();
}

#[test]
fn failed_seed_launch_can_retry_and_queries_continue_during_a_blocked_restart() {
    const HOST_WRAPPER_DIR: &str = "ZORN_TEST_HOST_WRAPPER_DIR";
    let Some(wrapper) = std::env::var_os(HOST_WRAPPER_DIR).map(PathBuf::from) else {
        if !sandbox() { return; }
        let f = Fixture::new();
        let host = std::env::var_os("ZORN_HOST").filter(|p| !p.is_empty()).map(PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../runtime/build/zorn-host"));
        symlink(host.canonicalize().unwrap(), f.path("real-host")).unwrap();
        let script = f.write("host-wrapper", r#"#!/bin/sh
dir=${0%/*}
if [ ! -f "$dir/attempted" ]; then
    : > "$dir/attempted"
    exit 1
fi
if [ -f "$dir/block" ]; then
    echo "$$" > "$dir/waiting"
    kill -STOP "$$"
fi
exec "$dir/real-host" "$@"
"#);
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "failed_seed_launch_can_retry_and_queries_continue_during_a_blocked_restart"])
            .env("ZORN_HOST", script).env(HOST_WRAPPER_DIR, &f.dir.0)
            .status().unwrap().success());
        return;
    };

    let mut f = Fixture::new();
    let mut d = bootstrap(&f);
    let root = ready(&mut d)["commit_id"].clone();
    let grant = d.proposal(&mut f, GRANT);
    let pending = d.ok("submit", grant);
    assert_eq!(pending["status"], "pending");
    let query = json!({"proposal_id": pending["proposal_id"]});

    fs::write(wrapper.join("block"), b"").unwrap();
    let mut restart = d.operator_stream();
    restart.get_mut().write_all(&frame("restart", "restart", &json!({}))).unwrap();
    let pid = eventually("the suspended replacement writer", || {
        let pid: libc::pid_t = fs::read_to_string(wrapper.join("waiting")).ok()?.trim().parse().ok()?;
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        stat.rsplit_once(") ")?.1.starts_with("T ").then_some(pid)
    });
    struct Paused(libc::pid_t);
    impl Drop for Paused {
        fn drop(&mut self) { unsafe { libc::kill(self.0, libc::SIGCONT) }; }
    }
    let paused = Paused(pid);
    fs::remove_file(wrapper.join("block")).unwrap();

    d.agent.get_ref().set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    assert_eq!(d.inspect()["status"], "recovering");
    assert_eq!(d.ok("proposal", query.clone()), pending);
    let mut op = d.operator_stream();
    op.get_ref().set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let review = exchange(&mut op, "review", &frame("review", "review", &query));
    assert_eq!(review["result"]["decision"], "pending", "{review}");
    let checkpoint = exchange(&mut op, "ckpt", &frame("ckpt", "checkpoint", &json!({})));
    assert_eq!((error_code(&checkpoint), &checkpoint["error"]["details"]["status"]),
        ("E_CELL_BUSY", &json!("recovering")));
    assert_eq!(error_code(&d.agent("source", json!({}))), "E_CELL_BUSY");

    drop(paused);
    let mut line = String::new();
    restart.read_line(&mut line).unwrap();
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["result"]["status"], "ready", "{reply}");
    assert_eq!(d.inspect()["commit_id"], root);
    assert_eq!(d.ok("proposal", query), pending, "restart is not approval");
    d.stop();
}

#[test]
fn live_journal_sync_cuts() {
    const MARKER: &str = "ZORN_TEST_SYNC_MARKER";
    let Some(marker) = std::env::var_os(MARKER).map(PathBuf::from) else {
        if !sandbox() { return; }
        // Scope the injector to a test subprocess. For host faults link the same hook
        // at build time and qualify that executable normally; never load a DSO in a cell host.
        let f = Fixture::new();
        let shim = f.path("cut.so");
        let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/managed_cut.c");
        assert!(Command::new("cc").args(["-std=c17", "-Wall", "-Wextra", "-Werror", "-fPIC", "-shared"])
            .arg(&tests).arg("-o").arg(&shim).status().unwrap().success());
        let marker = f.path("armed");
        let hook = f.path("cut.o");
        assert!(Command::new("cc").args(["-std=c17", "-Wall", "-Wextra", "-Werror", "-c"])
            .arg(format!("-DTEST_HOST_MARKER={}", json!(marker))).arg(tests).arg("-o").arg(&hook).status().unwrap().success());
        let build = f.path("build");
        let profile = build.join("zorn-host.profile");
        assert!(Command::new("make").args(["-s", "-j4", "-C"])
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../runtime"))
            .arg(format!("BUILD={}", build.display())).arg(format!("LDFLAGS=-Wl,--wrap=fsync {}", hook.display()))
            .arg(&profile).status().unwrap().success() && profile.is_file(), "fault-injected host did not qualify");
        assert!(Command::new(std::env::current_exe().unwrap()).args(["--exact", "live_journal_sync_cuts", "--nocapture"])
            .env("ZORN_HOST", build.join("zorn-host")).env("LD_PRELOAD", shim).env(MARKER, marker)
            .status().unwrap().success());
        return;
    };

    for (row, action, reason, status, count) in [
        ("agent_submit", "fail", Some("control_ledger_uncertain"), "not_committed", 41),
        ("agent_submit", "after", None, "not_committed", 41),
        ("operator_approve", "fail", Some("control_ledger_uncertain"), "not_committed", 41),
        ("host", "before", Some("dispatch_unresolved"), "committed", 42),
        ("host", "after", Some("dispatch_unresolved"), "committed", 42),
        ("supervisor_finish", "fail", Some("dispatch_unresolved"), "committed", 42),
        ("supervisor_finish", "after", None, "committed", 42),
    ] {
        let mut f = Fixture::new();
        let mut d = bootstrap(&f);
        let p = d.proposal(&mut f, if row == "operator_approve" { GRANT } else { REPAIR });
        let id = proposal_id(&p, CELL);
        let (file, tag) = if row == "host" { ("cell/journal.ndjson", format!("managed:{id}")) }
            else { ("control/ledger.ndjson", format!("\"op\":\"{row}\"")) };
        fs::write(&marker, format!("{}\n{tag}\n{action}", f.path(STORE).join(file).display())).unwrap();
        let mut operator_stream;
        let (stream, method, params) = if row == "operator_approve" {
            assert_eq!(d.ok("submit", p.clone())["status"], "pending");
            operator_stream = d.operator_stream();
            (&mut operator_stream, "approve", json!({"proposal_id": id}))
        } else {
            (&mut d.agent, "submit", p.clone())
        };
        stream.get_mut().write_all(&frame("cut", method, &params)).unwrap();
        let mut line = String::new();
        stream.read_line(&mut line).unwrap();
        assert!(!marker.exists(), "{row}/{action} never reached the requested sync: {line}");
        if let Some(reason) = reason {
            let reply: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(error_code(&reply), "E_TRANSPORT", "{row}/{action}: {line}");
            assert_eq!(reply["error"]["details"], json!({
                "status": "recovering", "reason": reason, "proposal_id": id,
            }));
            ready(&mut d); // the monitor must recover without a fresh daemon
        } else {
            assert!(line.is_empty(), "acknowledged before {row} sync: {line}");
            drop(d);
            d = reopen(&f);
            ready(&mut d);
        }
        let receipt = d.ok("proposal", json!({"proposal_id": id}));
        assert_eq!(receipt["status"], status, "{row}/{action}: {receipt}");
        assert_eq!(d.ok("submit", p), receipt);
        if row == "operator_approve" {
            assert_eq!(d.operator("approve", json!({"proposal_id": id}))["result"], receipt);
            assert_eq!(d.inspect()["granted"], json!([]));
        }
        assert_eq!(d.count(), count);
        d.stop();
    }
}
