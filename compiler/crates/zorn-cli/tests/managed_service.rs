//! `zornd` end to end (DESIGN.md §8.5.1): the production daemon, the private native host,
//! confined bubblewrap build jobs and a private temporary store, driven over the real agent
//! stream and operator socket. A host without a working bubblewrap sandbox fails these tests
//! unless `ZORN_MANAGED_SANDBOX_UNAVAILABLE=acknowledged` reports it as UNAVAILABLE.
#![cfg(target_os = "linux")]

#[path = "support/managed.rs"]
mod managed;

use std::fs::{self, DirBuilder};
use std::io::{BufRead, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use managed::*;
use serde_json::json;

const COUNTER: &str = include_str!("fixtures/counter.zorn");
const STEP3: &str = include_str!("fixtures/patch_step3.zorn");
const MIGRATE: &str = include_str!("fixtures/patch_v2.zorn");
const OVERFLOW: &str = include_str!("fixtures/patch_overflow.zorn");
const REJECTED: &str = include_str!("fixtures/patch_rejected.zorn");
const LOGGER: &str = include_str!("fixtures/logger.zorn");

/// A migration whose result violates the invariant before activation.
const BAD_MIGRATION: &str = "patch counter base #{{ir_hash}} {
    migrate CounterState#{{type_hash:CounterState}} -> CounterState (old) {
        return CounterState { step_size: 0, ..old };
    }
}
";

/// Resets the counter, then traps outside probation once it passes 20: the cell parks.
const PARKING: &str = "patch counter base #{{ir_hash}} {
    migrate CounterState#{{type_hash:CounterState}} -> CounterState (old) {
        return CounterState { count: 0, ..old };
    }

    fn counter.step(inout s: CounterState, dt: f64) -> void {
        if s.count > 20 {
            s.count = s.count + 9223372036854775807;
        } else {
            s.count = s.count + 1;
        }
    }
}
";

const REPAIR: &str = "patch counter base #{{ir_hash}} {
    migrate CounterState#{{type_hash:CounterState}} -> CounterState (old) {
        return CounterState { count: 0, ..old };
    }

    fn counter.step(inout s: CounterState, dt: f64) -> void {
        s.count = s.count + s.step_size;
    }
}
";

/// Changes state but keeps the program: same `ir_hash`, new commit.
const RESET: &str = "patch counter base #{{ir_hash}} {
    migrate CounterState#{{type_hash:CounterState}} -> CounterState (old) {
        return CounterState { count: 0, ..old };
    }
}
";

const LOG_PATCH: &str = "patch counter base #{{ir_hash}} {
    extern \"C\" fn zorn_log_i64(v: i64) caps [log] -> void;

    caps: [log];

    fn counter.step(inout s: CounterState, dt: f64) caps [log] -> void {
        zorn_log_i64(s.count);
        s.count = s.count + s.step_size;
    }
}
";

/// A state whose full projection is larger than one 16 MiB managed frame.
const BIG: &str = "struct Big {
    values: [i64; 1000000],
    n: i64,
}

cell big {
    state: Big;
    caps: [];
}

fn big.init() -> Big {
    return Big { values: [-9223372036854775807; 1000000], n: 0 };
}

fn big.step(inout s: Big, dt: f64) -> void {
    s.n = s.n + 1;
}
";

#[test]
fn seed_inspect_verify_and_commit_ordinary_and_layout_changing_patches() {
    if !sandbox() { return; }
    let mut f = Fixture::new();
    let seed = f.write("counter.zorn", COUNTER);
    let mut d = start(&f, "counter", "store", "run", &["--initial", seed.to_str().unwrap()]);
    let scratch = f.dir.0.display().to_string();

    // The operator endpoint is private; the agent sees no native path.
    let mode = fs::metadata(&d.operator).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let info = d.inspect();
    assert_eq!((info["cell"].as_str(), info["status"].as_str(), info["host_status"].as_str()), (Some("counter"), Some("ready"), Some("running")));
    assert_eq!(info["granted"], json!([]));
    assert!(!info.to_string().contains(&scratch), "{info}");
    let root = info["commit_id"].as_u64().unwrap();

    let source = d.ok("source", json!({}));
    assert_eq!((&source["ir_hash"], &source["commit_id"]), (&info["ir_hash"], &info["commit_id"]));
    assert!(source["text"].as_str().unwrap().contains("cell counter"));

    // Read-only queries and verify advance neither journal and record nothing.
    let (ledger, journal) = (f.ledger("store"), f.journal("store"));
    let step3 = d.proposal(&mut f, STEP3);
    let mut verify = step3.clone();
    verify.as_object_mut().unwrap().remove("nonce");
    let checked = d.ok("verify", verify.clone());
    assert_eq!(checked["added_caps"], json!([]));
    assert_ne!(checked["ir_hash"], info["ir_hash"]);
    assert_eq!(d.ok("verify", verify.clone()), checked);
    assert!(d.count() >= 0);
    let id = proposal_id(&step3, "counter");
    let unknown = d.agent("proposal", json!({"proposal_id": id}));
    assert_eq!((error_code(&unknown), &unknown["error"]["details"]["reason"]), ("E_BAD_REQUEST", &json!("unknown_proposal")));
    assert_eq!(d.inspect()["commit_id"], root);
    assert_eq!((f.ledger("store"), f.journal("store")), (ledger, journal), "a read-only query wrote a journal");

    // Ordinary code-only submit: committed with the host-authored note as the receipt.
    let receipt = d.ok("submit", step3.clone());
    assert_eq!((receipt["status"].as_str(), receipt["proposal_id"].as_str()), (Some("committed"), Some(id.as_str())), "{receipt}");
    let c1 = receipt["commit_id"].as_u64().unwrap();
    assert!(c1 > root);
    assert_eq!(receipt["generation"], 2);
    let host = records(&f.journal("store"));
    let commit = host_commit(&host, &format!("managed:{id}")).expect("host-authored managed commit");
    assert_eq!((commit["seq"].as_u64(), commit["parent"].as_u64(), &commit["ir_hash"], &commit["grants"]),
        (Some(c1), Some(root), &checked["ir_hash"], &json!([])));
    let (commit_id, ir, granted, _) = head(&mut d);
    assert_eq!((commit_id, ir, granted), (json!(c1), checked["ir_hash"].clone(), json!([])));
    let before = d.count();
    thread::sleep(Duration::from_millis(100));
    let after = d.count();
    assert!(after > before && (after - before) % 3 == 0, "step3 is not live: {before} -> {after}");

    // A repeated ID answers with its receipt and never reruns the patch.
    assert_eq!(d.ok("submit", step3.clone()), receipt);
    assert_eq!(d.ok("proposal", json!({"proposal_id": id})), receipt);
    assert_eq!(d.inspect()["commit_id"], c1);

    // Another proposal on the consumed base is stale, even with the same program hash.
    let mut competing = step3.clone();
    competing["nonce"] = json!(f.nonce());
    assert_eq!(error_code(&d.agent("submit", competing)), "E_PATCH_STALE_BASE");
    assert_eq!(error_code(&d.agent("verify", verify)), "E_PATCH_STALE_BASE");
    let repair = d.proposal(&mut f, RESET);
    let same = d.ok("submit", repair.clone());
    assert_eq!(same["status"], "committed", "{same}");
    let c2 = same["commit_id"].as_u64().unwrap();
    assert_eq!(d.inspect()["ir_hash"], checked["ir_hash"], "an A→A repair keeps the program hash");
    // Repeating the repair's ID must not reset the counter a second time.
    let deadline = Instant::now() + Duration::from_secs(5);
    while d.count() < 30 { assert!(Instant::now() < deadline, "the cell does not tick"); thread::sleep(Duration::from_millis(10)); }
    assert_eq!(d.ok("submit", repair.clone()), same);
    assert!(d.count() >= 30, "a repeated repair ID was dispatched again");
    assert_eq!(d.inspect()["commit_id"], c2);
    let mut stale = repair.clone();
    stale["nonce"] = json!(f.nonce());
    let refused = d.agent("submit", stale);
    assert_eq!(error_code(&refused), "E_PATCH_STALE_BASE", "same IR, older commit: {refused}");
    assert_eq!(refused["error"]["details"]["commit_id"], c2);

    // Layout-changing submit with migration.
    let migrate = d.proposal(&mut f, MIGRATE);
    let migrated = d.ok("submit", migrate);
    assert_eq!(migrated["status"], "committed", "{migrated}");
    let c3 = migrated["commit_id"].as_u64().unwrap();
    let state = d.ok("state", json!({}));
    assert_eq!(state["value"]["multiplier"], 2, "{state}");
    let (commit_id, _, granted, _) = head(&mut d);
    assert_eq!((commit_id, granted), (json!(c3), json!([])));
    assert_eq!(migrated["generation"], 4);

    // Operator review of a grant-free proposal: exact text, not-required decision; a repeated
    // decision reports the recorded outcome.
    let review = d.operator("review", json!({"proposal_id": id}));
    assert_eq!(review["ok"], true, "{review}");
    assert_eq!((&review["result"]["source"], &review["result"]["decision"], &review["result"]["base_commit"]),
        (&step3["source"], &json!("not_required"), &json!(root)));
    assert_eq!(d.operator("approve", json!({"proposal_id": id}))["result"], receipt);

    // A definite checkpoint I/O veto is not recovery and does not lose the private stream.
    let checkpoints = f.path("store/cell/checkpoints");
    let anchors = f.path("saved-checkpoints");
    fs::rename(&checkpoints, &anchors).unwrap();
    fs::write(&checkpoints, b"not a directory").unwrap();
    let veto = d.operator("checkpoint", json!({}));
    fs::remove_file(&checkpoints).unwrap();
    fs::rename(&anchors, &checkpoints).unwrap();
    assert_eq!(error_code(&veto), "E_STORE_WRITE", "{veto}");
    assert_eq!(d.inspect()["status"], "ready");
    let checkpoint = d.operator("checkpoint", json!({}));
    assert_eq!(checkpoint["ok"], true, "{checkpoint}");

    // Roles are fixed by endpoint.
    assert_eq!(error_code(&d.agent("review", json!({"proposal_id": id}))), "E_UNKNOWN_METHOD");
    assert_eq!(error_code(&d.agent("restart", json!({}))), "E_UNKNOWN_METHOD");
    assert_eq!(error_code(&d.operator("submit", step3.clone())), "E_UNKNOWN_METHOD");
    let v1 = exchange(&mut d.agent, "x", b"{\"v\":1,\"id\":\"x\",\"method\":\"inspect\",\"params\":{}}\n");
    assert_eq!(error_code(&v1), "E_BAD_REQUEST");
    let extra = d.agent("verify", json!({"base_commit": c3, "base_ir_hash": checked["ir_hash"], "source": "", "grant": ["log"]}));
    assert_eq!(error_code(&extra), "E_BAD_REQUEST");
    d.stop();

    // A second daemon refuses a live store; a reopened daemon continues from the durable head.
    let mut first = start(&f, "counter", "store", "run", &[]);
    let info = first.inspect();
    assert_eq!((&info["commit_id"], &info["granted"], &info["status"]), (&json!(c3), &json!([]), &json!("ready")));
    assert!(info["restored_tick"].is_u64(), "{info}");
    assert_eq!(first.ok("state", json!({}))["value"]["multiplier"], 2);
    assert_eq!(first.ok("proposal", json!({"proposal_id": id})), receipt);
    let (error, code) = launch(&f, "counter", "store", "run2", &[]).err().expect("second daemon on one store");
    assert_eq!((error["error"]["code"].as_str(), code), (Some("E_STORE_LOCKED"), 4), "{error}");
    assert_eq!(first.inspect()["status"], "ready");
    first.stop();
}

#[cfg(feature = "bench-managed")]
#[test]
fn managed_warm_verification_reuses_certificates_end_to_end() {
    if !sandbox() { return; }
    let counts = |daemon: &Daemon| {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let line = {
                let text = daemon.stderr.lock().unwrap();
                text.rsplit_once('\n').and_then(|(complete, _)| complete.lines().rev()
                    .find_map(|line| line.strip_prefix("zorn_reuse ").map(str::to_owned)))
            };
            if let Some(line) = line {
                let mut values = line.split_whitespace();
                return (values.next().unwrap().parse::<bool>().unwrap(), values.next().unwrap().parse::<usize>().unwrap(),
                    values.next().unwrap().parse::<usize>().unwrap(), values.next().unwrap().parse::<usize>().unwrap());
            }
            assert!(Instant::now() < deadline, "missing reuse report");
            thread::sleep(Duration::from_millis(10));
        }
    };
    for wire in ["2", "3"] {
        let mut f = Fixture::new();
        let seed = f.write("counter.zorn", COUNTER);
        let args = ["--initial", seed.to_str().unwrap()];
        let mut cold = launch_with_env(&f, "counter", "cold-store", "cold-run", &args,
            &[("ZORN_CACHE", "off"), ("ZORN_MANAGED_WIRE", wire)]).unwrap();
        let mut warm = launch_with_env(&f, "counter", "warm-store", "warm-run", &args,
            &[("ZORN_CACHE", "on"), ("ZORN_MANAGED_WIRE", wire)]).unwrap();
        let mut verify = cold.proposal(&mut f, STEP3);
        verify.as_object_mut().unwrap().remove("nonce");
        let checked = cold.ok("verify", verify.clone());
        assert_eq!(warm.ok("verify", verify), checked);
        let cold_counts = counts(&cold);
        assert!(!cold_counts.0 && cold_counts.3 == 0, "wire {wire} cold path");
        let warm_counts = counts(&warm);
        assert!(warm_counts.0 && warm_counts.3 > 0, "wire {wire} warm path");
        assert_eq!(warm_counts.1, warm_counts.2 + warm_counts.3, "wire {wire} unit counts");
        cold.stop();
        warm.stop();
    }
}

#[cfg(feature = "bench-managed")]
#[test]
fn managed_native_fragments_preserve_live_edits_and_rollback() {
    if !sandbox() { return; }
    let timings = |daemon: &Daemon, count: usize| {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let rows: Vec<serde_json::Value> = daemon.stderr.lock().unwrap().lines()
                .filter_map(|line| line.strip_prefix("zorn_native "))
                .filter_map(|line| serde_json::from_str(line).ok()).collect();
            if rows.len() >= count { break rows.last().unwrap().clone(); }
            assert!(Instant::now() < deadline, "missing native timing record");
            thread::sleep(Duration::from_millis(10));
        }
    };
    let mut source = COUNTER.replace("s.count + s.step_size", "rule_0(s.count)");
    for i in 0..32 {
        source.push_str(&format!("\nfn rule_{i}(x: i64) -> i64 {{ return rule_{}(x); }}\n", i + 1));
    }
    source.push_str("\nfn rule_32(x: i64) -> i64 { return x + 1; }\n");
    let edit = "patch counter base #{{ir_hash}} { fn rule_32(x: i64) -> i64 { return x + 2; } }";

    for wire in ["2", "3"] {
        let mut f = Fixture::new();
        let seed = f.write("counter.zorn", &source);
        let args = ["--initial", seed.to_str().unwrap()];
        let mut cold = launch_with_env(&f, "counter", "cold-store", "cold-run", &args,
            &[("ZORN_CACHE", "off"), ("ZORN_MANAGED_WIRE", wire), ("ZORN_MANAGED_JOB_WALL_MS", "60000")]).unwrap();
        let mut warm = launch_with_env(&f, "counter", "warm-store", "warm-run", &args,
            &[("ZORN_CACHE", "on"), ("ZORN_MANAGED_WIRE", wire), ("ZORN_MANAGED_JOB_WALL_MS", "60000")]).unwrap();
        assert_eq!(timings(&cold, 1)["hits"], 0);
        assert_eq!(timings(&warm, 1)["hits"], 0);
        assert_eq!(head(&mut cold), head(&mut warm));

        let proposal = cold.proposal(&mut f, edit);
        let mut stale = proposal.clone();
        stale.as_object_mut().unwrap().remove("nonce");
        let a = cold.ok("submit", proposal.clone());
        let b = warm.ok("submit", proposal);
        assert_eq!(a, b);
        assert_eq!(a["status"], "committed");
        assert_eq!(head(&mut cold), head(&mut warm));
        assert_eq!(timings(&cold, 2)["hits"], 0);
        let warm_timing = timings(&warm, 2);
        assert!(warm_timing["hits"].as_u64().unwrap() > 0, "wire {wire}: {warm_timing}");
        assert!(warm_timing["misses"].as_u64().unwrap() > 0, "wire {wire}: {warm_timing}");
        let before = warm.count();
        thread::sleep(Duration::from_millis(100));
        let delta = warm.count() - before;
        assert!(delta > 0 && delta % 2 == 0, "changed transitive leaf is not live: {delta}");
        assert_eq!(error_code(&cold.agent("verify", stale.clone())), "E_PATCH_STALE_BASE");
        assert_eq!(error_code(&warm.agent("verify", stale)), "E_PATCH_STALE_BASE");

        let cross = "patch counter base #{{ir_hash}} { \
            fn rule_31(x: i64) -> i64 { return rule_32(x, 3); } \
            fn rule_32(x: i64, n: i64) -> i64 { return x + n; } }";
        let proposal = cold.proposal(&mut f, cross);
        assert_eq!(cold.ok("submit", proposal.clone()), warm.ok("submit", proposal));
        assert_eq!(head(&mut cold), head(&mut warm));
        assert_eq!(timings(&warm, 3)["hits"], 0, "wire {wire}: prototype changes invalidate groups");
        let before = warm.count();
        thread::sleep(Duration::from_millis(100));
        let delta = warm.count() - before;
        assert!(delta > 0 && delta % 3 == 0, "changed signature is not live: {delta}");

        for entry in fs::read_dir(f.path("warm-run/compiler-cache/native-fragments")).unwrap() {
            fs::write(entry.unwrap().path(), b"truncated").unwrap();
        }
        let repaired = "patch counter base #{{ir_hash}} { \
            fn rule_32(x: i64, n: i64) -> i64 { return x + n + 1; } }";
        let proposal = cold.proposal(&mut f, repaired);
        assert_eq!(cold.ok("submit", proposal.clone()), warm.ok("submit", proposal));
        assert_eq!(head(&mut cold), head(&mut warm));
        assert_eq!(timings(&warm, 4)["hits"], 0, "wire {wire}: damaged fragments must miss");
        let before = warm.count();
        thread::sleep(Duration::from_millis(100));
        let delta = warm.count() - before;
        assert!(delta > 0 && delta % 4 == 0, "cache fallback changed behavior: {delta}");

        let before = head(&mut cold);
        let proposal = cold.proposal(&mut f, OVERFLOW);
        for result in [cold.ok("submit", proposal.clone()), warm.ok("submit", proposal)] {
            assert_eq!(result["status"], "failed");
            assert_eq!(result["error"]["code"], "E_PROBATION_TRAP");
            assert_eq!(result["error"]["details"]["rolled_back"], true);
        }
        assert_eq!(head(&mut cold), before);
        assert_eq!(head(&mut warm), before);
        cold.stop();
        warm.stop();
    }
}

#[test]
fn paused_managed_native_edits_compare_from_identical_state() {
    if !sandbox() { return; }
    let mut f = Fixture::new();
    let real = std::env::var_os("ZORN_HOST").map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../runtime/build/zorn-host"))
        .canonicalize().unwrap();
    let target = real.to_string_lossy().replace('\'', "'\\''");
    let wrapper = f.write("paused-host", &format!("#!/bin/sh\nexec '{target}' --paused \"$@\"\n"));
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();
    let mut source = COUNTER.replace("s.count + s.step_size", "rule_0(s.count)");
    for i in 0..32 {
        source.push_str(&format!("\nfn rule_{i}(x: i64) -> i64 {{ return rule_{}(x); }}\n", i + 1));
    }
    source.push_str("\nfn rule_32(x: i64) -> i64 { return x + 1; }\n");
    let seed = f.write("paused-counter.zorn", &source);
    let args = ["--initial", seed.to_str().unwrap()];
    let host = wrapper.to_str().unwrap();
    let mut cold = launch_with_env(&f, "counter", "paused-cold-store", "paused-cold-run", &args,
        &[("ZORN_HOST", host), ("ZORN_CACHE", "off"), ("ZORN_MANAGED_WIRE", "3"), ("ZORN_MANAGED_JOB_WALL_MS", "60000")]).unwrap();
    let mut warm = launch_with_env(&f, "counter", "paused-warm-store", "paused-warm-run", &args,
        &[("ZORN_HOST", host), ("ZORN_CACHE", "on"), ("ZORN_MANAGED_WIRE", "3"), ("ZORN_MANAGED_JOB_WALL_MS", "60000")]).unwrap();
    assert_eq!(cold.inspect()["host_status"], "paused");
    assert_eq!(warm.inspect()["host_status"], "paused");
    let original = cold.ok("state", json!({}))["value"].clone();
    assert_eq!(original, warm.ok("state", json!({}))["value"]);
    assert_eq!(original["count"], 0);
    let edit = "patch counter base #{{ir_hash}} { fn rule_32(x: i64) -> i64 { return x + 2; } }";
    let proposal = cold.proposal(&mut f, edit);
    assert_eq!(cold.ok("submit", proposal.clone()), warm.ok("submit", proposal));
    let state = cold.ok("state", json!({}))["value"].clone();
    assert_eq!(state, warm.ok("state", json!({}))["value"]);
    assert_eq!(state["count"], 2);
    let before = head(&mut cold);
    let rollback = cold.proposal(&mut f, OVERFLOW);
    for result in [cold.ok("submit", rollback.clone()), warm.ok("submit", rollback)] {
        assert_eq!(result["error"]["code"], "E_PROBATION_TRAP");
        assert_eq!(result["error"]["details"]["rolled_back"], true);
    }
    assert_eq!(cold.ok("state", json!({}))["value"], state);
    assert_eq!(warm.ok("state", json!({}))["value"], state);
    assert_eq!(head(&mut cold), before);
    assert_eq!(head(&mut warm), before);
    cold.stop();
    warm.stop();
}

#[test]
fn cold_and_warm_managed_patches_have_the_same_probation_outcomes() {
    if !sandbox() { return; }
    let mut f = Fixture::new();
    let seed = f.write("counter.zorn", COUNTER);
    let args = ["--initial", seed.to_str().unwrap()];
    let mut cold = launch_with_env(&f, "counter", "cold-store", "cold-run", &args, &[("ZORN_CACHE", "off")]).unwrap();
    let mut warm = launch_with_env(&f, "counter", "warm-store", "warm-run", &args, &[("ZORN_CACHE", "on")]).unwrap();
    let original = head(&mut cold);
    assert_eq!(head(&mut warm), original);

    for (patch, code, rolled_back) in [(BAD_MIGRATION, "E_INVARIANT_VIOLATION", false), (OVERFLOW, "E_PROBATION_TRAP", true)] {
        let proposal = cold.proposal(&mut f, patch);
        let a = cold.ok("submit", proposal.clone());
        let b = warm.ok("submit", proposal);
        for result in [&a, &b] {
            assert_eq!(result["status"], "failed");
            assert_eq!(result["error"]["code"], code);
            assert_eq!(result["error"]["details"]["rolled_back"], rolled_back);
        }
        assert_eq!(head(&mut cold), original);
        assert_eq!(head(&mut warm), original);
    }

    let proposal = cold.proposal(&mut f, STEP3);
    let mut verify = proposal.clone();
    verify.as_object_mut().unwrap().remove("nonce");
    let checked = cold.ok("verify", verify.clone());
    assert_eq!(warm.ok("verify", verify.clone()), checked);
    let a = cold.ok("submit", proposal.clone());
    let b = warm.ok("submit", proposal);
    assert_eq!(a, b);
    assert_eq!(a["status"], "committed");
    assert_eq!(head(&mut cold), head(&mut warm));
    assert_eq!(error_code(&cold.agent("verify", verify.clone())), "E_PATCH_STALE_BASE");
    assert_eq!(error_code(&warm.agent("verify", verify)), "E_PATCH_STALE_BASE");
    cold.stop();
    warm.stop();
}

#[test]
fn refused_and_rolled_back_submissions_leave_head_and_grants_untouched() {
    if !sandbox() { return; }
    let mut f = Fixture::new();
    let seed = f.write("counter.zorn", COUNTER);
    let mut d = start(&f, "counter", "store", "run", &["--initial", seed.to_str().unwrap()]);
    let original = head(&mut d);

    let unchanged = |d: &mut Daemon, what: &str| {
        assert_eq!(head(d), original, "{what} changed the durable head or grants");
    };

    // Wrong bases and compiler diagnostics never create a proposal.
    let mut wrong = d.proposal(&mut f, STEP3);
    wrong["base_ir_hash"] = json!("0".repeat(64));
    assert_eq!(error_code(&d.agent("submit", wrong.clone())), "E_PATCH_STALE_BASE");
    let mut wrong_commit = d.proposal(&mut f, STEP3);
    wrong_commit["base_commit"] = json!(original.0.as_u64().unwrap() + 7);
    assert_eq!(error_code(&d.agent("submit", wrong_commit)), "E_PATCH_STALE_BASE");
    unchanged(&mut d, "a stale base");

    let rejected = d.proposal(&mut f, REJECTED);
    let reply = d.agent("submit", rejected.clone());
    error_code(&reply);
    let diagnostics = reply["error"]["details"]["diagnostics"].as_array().expect("compiler diagnostics");
    assert!(diagnostics.iter().any(|d| d["severity"] == "error"), "{reply}");
    let lookup = d.agent("proposal", json!({"proposal_id": proposal_id(&rejected, "counter")}));
    assert_eq!(lookup["error"]["details"]["reason"], "unknown_proposal");
    unchanged(&mut d, "a rejected patch");

    let log = d.proposal(&mut f, LOG_PATCH);
    let verified = { let mut v = log.clone(); v.as_object_mut().unwrap().remove("nonce"); d.ok("verify", v) };
    assert_eq!(verified["added_caps"], json!(["log"]));
    let receipt = d.ok("submit", log.clone());
    let id = proposal_id(&log, "counter");
    assert_eq!(receipt, json!({"status": "pending", "proposal_id": id}));
    assert_eq!(d.ok("proposal", json!({"proposal_id": id})), receipt);
    unchanged(&mut d, "a capability request");

    // Invalid migration (invariant gate) and failed probation: terminal failed receipts.
    let bad = d.proposal(&mut f, BAD_MIGRATION);
    let receipt = d.ok("submit", bad.clone());
    assert_eq!((receipt["status"].as_str(), receipt["error"]["code"].as_str()), (Some("failed"), Some("E_INVARIANT_VIOLATION")), "{receipt}");
    assert_eq!(receipt["error"]["details"]["rolled_back"], false);
    unchanged(&mut d, "an invalid migration");
    let overflow = d.proposal(&mut f, OVERFLOW);
    let receipt = d.ok("submit", overflow.clone());
    assert_eq!((receipt["status"].as_str(), receipt["error"]["code"].as_str()), (Some("failed"), Some("E_PROBATION_TRAP")), "{receipt}");
    assert_eq!(receipt["error"]["details"]["rolled_back"], true);
    assert!(!receipt.to_string().contains(&f.dir.0.display().to_string()), "{receipt}");
    unchanged(&mut d, "a probation rollback");
    assert_eq!(d.ok("proposal", json!({"proposal_id": proposal_id(&overflow, "counter")})), receipt);
    assert_eq!(d.ok("submit", overflow), receipt, "a repeated failed ID is not dispatched again");
    let state = d.inspect();
    assert_eq!(state["host_status"], "running", "{state}");
    assert!(!records(&f.journal("store")).iter().any(|r| r["type"] == "commit" && r["note"] != ""), "no managed commit");
    d.stop();
}

#[test]
fn parked_fault_is_projected_repaired_and_resumed_by_the_operator() {
    if !sandbox() { return; }
    let mut f = Fixture::new();
    let seed = f.write("counter.zorn", COUNTER);
    let mut d = start(&f, "counter", "store", "run", &["--initial", seed.to_str().unwrap()]);

    let parking = d.proposal(&mut f, PARKING);
    let receipt = d.ok("submit", parking);
    assert_eq!(receipt["status"], "committed", "{receipt}");
    let deadline = Instant::now() + Duration::from_secs(10);
    let fault = loop {
        let info = d.inspect();
        if info["host_status"] == "parked" { break info["last_fault"].clone(); }
        assert!(Instant::now() < deadline, "the cell did not park: {info}");
        thread::sleep(Duration::from_millis(20));
    };
    assert_eq!((fault["kind"].as_str(), fault["phase"].as_str()), (Some("trap"), Some("step")), "{fault}");
    assert_eq!(d.inspect()["status"], "ready", "a parked language fault keeps the service ready");

    // Operator resume re-checks invariants; the unrepaired step parks the cell again.
    let resumed = d.operator("resume", json!({}));
    assert_eq!(resumed["result"]["status"], "running", "{resumed}");

    // The agent repairs the parked cell; a successful patch resumes it.
    let repair = d.proposal(&mut f, REPAIR);
    let receipt = d.ok("submit", repair);
    assert_eq!(receipt["status"], "committed", "{receipt}");
    let before = d.count();
    thread::sleep(Duration::from_millis(100));
    assert!(d.count() > before);
    assert_eq!(d.inspect()["host_status"], "running");
    assert_eq!(error_code(&d.operator("resume", json!({}))), "E_NOT_PARKED");

    // Explicit restart: the durable head comes back with its restored tick.
    let commit = d.inspect()["commit_id"].clone();
    let restarted = d.operator("restart", json!({}));
    assert_eq!(restarted["result"]["status"], "ready", "{restarted}");
    let info = d.inspect();
    assert_eq!((&info["commit_id"], &info["host_status"]), (&commit, &json!("running")), "{info}");
    assert!(info["restored_tick"].is_u64(), "{info}");
    assert!(info["skipped_exec"].is_array(), "{info}");
    d.stop();
}

#[test]
fn a_large_state_is_refused_whole_and_served_by_a_narrower_projection() {
    if !sandbox() { return; }
    let f = Fixture::new();
    let seed = f.write("big.zorn", BIG);
    let mut d = start(&f, "big", "store", "run", &["--initial", seed.to_str().unwrap()]);
    let commit = d.inspect()["commit_id"].clone();
    let journal = f.journal("store");

    let whole = d.agent("state", json!({"path": "values", "limit": 1000000}));
    assert_eq!((error_code(&whole), &whole["error"]["details"]["reason"]), ("E_BAD_REQUEST", &json!("result_limit")), "{}", whole["error"]);
    let narrow = d.ok("state", json!({"path": "values", "offset": 10, "limit": 4}));
    assert_eq!(narrow["value"], json!(vec![-9223372036854775807i64; 4]));
    assert_eq!((&narrow["truncated"], &narrow["total"]), (&json!(true), &json!(1000000)));
    assert_eq!(d.ok("state", json!({"path": "values", "offset": 10, "limit": 4})), narrow, "repeatable projection");
    let info = d.inspect();
    assert_eq!((&info["status"], &info["commit_id"]), (&json!("ready"), &commit), "the private host stream survived");
    assert_eq!(f.journal("store"), journal);
    d.stop();
}

#[test]
fn launch_refuses_unsafe_or_inconsistent_stores_and_flags() {
    if !sandbox() { return; }
    let f = Fixture::new();
    let seed = f.write("counter.zorn", COUNTER);
    let seed = seed.to_str().unwrap();

    let usage = launch(&f, "counter", "store", "run", &["--grant", "log"]).err().unwrap();
    assert_eq!((usage.0["error"]["code"].as_str(), usage.1), (Some("E_USAGE"), 2), "{}", usage.0);
    let unknown = launch(&f, "counter", "store", "run", &["--socket", "x"]).err().unwrap();
    assert_eq!(unknown.1, 2);

    // Reopen without a bootstrapped store.
    DirBuilder::new().mode(0o700).create(f.path("empty")).unwrap();
    let missing = launch(&f, "counter", "empty", "run", &[]).err().unwrap();
    assert_eq!(missing.0["error"]["code"], "E_NO_STORE", "{}", missing.0);

    // Never import an unmarked nonempty store.
    DirBuilder::new().mode(0o700).create(f.path("foreign")).unwrap();
    fs::write(f.path("foreign/journal.ndjson"), b"").unwrap();
    let foreign = launch(&f, "counter", "foreign", "run", &["--initial", seed]).err().unwrap();
    assert_eq!((foreign.0["error"]["code"].as_str(), foreign.1), (Some("E_STORE_MISMATCH"), 4), "{}", foreign.0);
    assert_eq!(fs::read_dir(f.path("foreign")).unwrap().count(), 1, "the foreign store was modified");

    // Seed grants must cover the declared caps; the seed must define --cell.
    let logger = f.write("logger.zorn", LOGGER);
    let caps = launch(&f, "logger", "logger", "run", &["--initial", logger.to_str().unwrap()]).err().unwrap();
    assert_eq!(caps.0["error"]["code"], "E_CAP_NOT_GRANTED", "{}", caps.0);
    let wrong = launch(&f, "other", "other", "run", &["--initial", seed]).err().unwrap();
    assert_eq!(wrong.0["error"]["code"], "E_CELL_MISMATCH", "{}", wrong.0);

    // The limit concerns canonical source, not whitespace in the operator's seed file.
    let padded = f.write("padded.zorn", &format!("{LOGGER}\n{}", " ".repeat(1 << 20)));
    let mut d = start(&f, "logger", "logger", "run", &["--initial", padded.to_str().unwrap(), "--grant", "log"]);
    assert!(d.ok("source", json!({}))["text"].as_str().unwrap().len() < 1 << 20);
    assert_eq!(d.inspect()["granted"], json!(["log"]));
    // A competing daemon must not touch the live daemon's output or bootstrap another store.
    let output = f.write("run/builds/in-flight", "first daemon's build");
    let conflict = launch(&f, "counter", "competing", "run", &["--initial", seed]).err().unwrap();
    assert_eq!((conflict.0["error"]["code"].as_str(), conflict.1), (Some("E_STORE_LOCKED"), 4));
    assert_eq!(fs::read_to_string(output).unwrap(), "first daemon's build");
    assert!(!f.path("competing").exists());
    assert_eq!(d.inspect()["status"], "ready");
    d.stop();
    let regrant = launch(&f, "logger", "logger", "run", &["--initial", logger.to_str().unwrap(), "--grant", "clock,log"]).err().unwrap();
    assert_eq!((regrant.0["error"]["code"].as_str(), regrant.1), (Some("E_STORE_MISMATCH"), 4), "{}", regrant.0);
    let mut again = start(&f, "logger", "logger", "run", &[]);
    assert_eq!(again.inspect()["granted"], json!(["log"]));
    again.stop();
}

/// A §8.8 request pinned to `base`.
fn nav(base: &serde_json::Value, query: serde_json::Value) -> serde_json::Value {
    json!({"schema": "zorn.navigation/v1", "base": base, "query": query})
}

fn function(name: &str) -> serde_json::Value {
    json!({"kind": "function", "name": name})
}

/// Delegated navigation (DESIGN.md §8.8.3) over the real agent stream: one published commit and
/// IR per answer, bounded pages, no write, no path, and an ordinary exact-base edit afterwards.
#[test]
fn delegated_navigation_answers_for_one_published_commit_and_ir() {
    if !sandbox() { return; }
    let mut f = Fixture::new();
    let seed = f.write("counter.zorn", COUNTER);
    let mut d = start(&f, "counter", "store", "run", &["--initial", seed.to_str().unwrap()]);
    let scratch = f.dir.0.display().to_string();
    let info = d.inspect();
    let base = d.ok("navigation_base", json!({}))["base"].clone();
    assert_eq!((&base["commit_id"], &base["ir_hash"]), (&info["commit_id"], &info["ir_hash"]), "{base}");
    let target = base["target"].as_str().unwrap();
    assert!(target.len() == 33 && target.starts_with('m'), "{base}");
    assert!(base["generation"].is_u64(), "{base}");
    let (ledger, journal) = (f.ledger("store"), f.journal("store"));

    // Locate the step, then read exactly its declaration in pages under the same base.
    let found = d.ok("navigate", nav(&base, json!({"kind": "symbols", "name": "step"})));
    assert_eq!((&found["status"], &found["total"], &found["base"]), (&json!("ok"), &json!(1), &base), "{found}");
    assert_eq!(found["items"][0]["def"], function("counter.step"));
    let span = found["items"][0]["span"].clone();
    let source = d.ok("source", json!({}))["text"].as_str().unwrap().to_string();
    let declaration = &source[span[0].as_u64().unwrap() as usize..span[1].as_u64().unwrap() as usize];
    assert!(declaration.starts_with("fn counter.step("), "{declaration}");
    let (mut text, mut offset, mut pages) = (String::new(), json!(0), 0);
    while !offset.is_null() {
        let mut request = nav(&base, json!({"kind": "snippet", "def": function("counter.step")}));
        request["offset"] = offset;
        request["limit"] = json!(16);
        let page = d.ok("navigate", request);
        assert!(page["text"].as_str().unwrap().len() <= 16, "{page}");
        text.push_str(page["text"].as_str().unwrap());
        offset = page["next_offset"].clone();
        pages += 1;
    }
    assert_eq!((text.as_str(), pages > 2), (declaration, true));
    let writes = d.ok("navigate", nav(&base, json!({"kind": "accesses", "def": {"kind": "field", "name": "CounterState.count"}, "mode": "write"})));
    assert_eq!((&writes["status"], &writes["items"][0]["function"]), (&json!("ok"), &function("counter.step")), "{writes}");
    let foreign = d.ok("navigate", nav(&base, json!({"kind": "snippet", "def": function("other.step")})));
    assert_eq!((&foreign["status"], &foreign["span"]), (&json!("no_match"), &json!(null)), "{foreign}");

    // Refusals: no authorized window, malformed or oversized requests, no unbound mutation field.
    let visual = d.agent("navigate", nav(&base, json!({"kind": "visible_objects", "frame": {"window": "w", "present": 1}})));
    assert_eq!(error_code(&visual), "E_NAVIGATION_DENIED");
    assert!(visual["error"]["details"].get("actual").is_none(), "a denial reports no live base: {visual}");
    let mut unbound = nav(&base, json!({"kind": "symbols", "name": "step"}));
    unbound["source"] = json!("patch counter base #0 {}");
    assert_eq!(error_code(&d.agent("navigate", unbound)), "E_BAD_REQUEST");
    let mut wide = nav(&base, json!({"kind": "symbols", "name": "step"}));
    wide["limit"] = json!(65);
    assert_eq!(error_code(&d.agent("navigate", wide)), "E_BAD_REQUEST");
    for method in ["exec", "eval", "call", "tick", "apply"] {
        assert_eq!(error_code(&d.agent(method, json!({}))), "E_UNKNOWN_METHOD", "{method}");
    }
    let replies = [&found, &writes, &visual].map(|v| v.to_string());
    assert!(replies.iter().all(|r| !r.contains(&scratch)), "{replies:?}");
    assert_eq!((f.ledger("store"), f.journal("store")), (ledger, journal), "a navigation query wrote a journal");

    // An ordinary exact-base edit from the located definition; the old base is then stale.
    let edit = json!({"base_commit": base["commit_id"], "base_ir_hash": base["ir_hash"], "nonce": f.nonce(),
        "source": STEP3.replace("{{ir_hash}}", base["ir_hash"].as_str().unwrap())});
    let mut verify = edit.clone();
    verify.as_object_mut().unwrap().remove("nonce");
    assert_eq!(d.ok("verify", verify)["added_caps"], json!([]));
    assert_eq!(d.ok("submit", edit.clone())["status"], "committed");
    let next = d.ok("navigation_base", json!({}))["base"].clone();
    assert_ne!(next["ir_hash"], base["ir_hash"]);
    assert_eq!(next["target"], base["target"], "the same host incarnation");
    let stale = d.agent("navigate", nav(&base, json!({"kind": "symbols", "name": "step"})));
    assert_eq!(error_code(&stale), "E_NAVIGATION_STALE_BASE");
    assert_eq!((&stale["error"]["details"]["expected"], &stale["error"]["details"]["actual"]), (&base, &next), "{stale}");
    let step = d.ok("navigate", nav(&next, json!({"kind": "snippet", "def": function("counter.step")})));
    assert!(step["text"].as_str().unwrap().contains("s.count + 3"), "{step}");
    let mut again = edit.clone();
    again["nonce"] = json!(f.nonce());
    assert_eq!(error_code(&d.agent("submit", again)), "E_PATCH_STALE_BASE");

    // A same-IR repair moves the commit: the old pair is stale although the hash is current.
    let reset = d.proposal(&mut f, RESET);
    assert_eq!(d.ok("submit", reset)["status"], "committed");
    let repaired = d.ok("navigation_base", json!({}))["base"].clone();
    assert_eq!(repaired["ir_hash"], next["ir_hash"]);
    assert_ne!(repaired["commit_id"], next["commit_id"]);
    let stale = d.agent("navigate", nav(&next, json!({"kind": "symbols", "name": "step"})));
    assert_eq!(error_code(&stale), "E_NAVIGATION_STALE_BASE");
    assert_eq!(stale["error"]["details"]["actual"], repaired);

    // A rolled-back proposal and an unapproved one publish nothing: the base still answers.
    let overflow = d.proposal(&mut f, OVERFLOW);
    assert_eq!(d.ok("submit", overflow)["status"], "failed");
    let log = d.proposal(&mut f, LOG_PATCH);
    assert_eq!(d.ok("submit", log)["status"], "pending");
    assert_eq!(d.ok("navigation_base", json!({}))["base"], repaired);
    let same = d.ok("navigate", nav(&repaired, json!({"kind": "snippet", "def": function("counter.step")})));
    assert_eq!(same["text"], step["text"]);
    assert_eq!(same["base"], repaired);

    // A new host incarnation is a new target, even for the same durable commit.
    assert_eq!(d.operator("restart", json!({}))["result"]["status"], "ready");
    let relaunched = d.ok("navigation_base", json!({}))["base"].clone();
    assert_eq!((&relaunched["commit_id"], &relaunched["ir_hash"]), (&repaired["commit_id"], &repaired["ir_hash"]));
    assert_ne!(relaunched["target"], repaired["target"]);
    assert_eq!(error_code(&d.agent("navigate", nav(&repaired, json!({"kind": "symbols", "name": "step"})))), "E_NAVIGATION_STALE_BASE");
    assert_eq!(d.ok("navigate", nav(&relaunched, json!({"kind": "symbols", "name": "step"})))["status"], "ok");

    // An oversized request line is refused without correlation and ends this stream.
    let huge = frame("huge", "navigate", &nav(&relaunched, json!({"kind": "symbols", "name": "x".repeat(1 << 20)})));
    d.agent.get_mut().write_all(&huge).unwrap();
    let mut line = String::new();
    d.agent.read_line(&mut line).unwrap();
    let refused: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!((&refused["id"], &refused["error"]["details"]["reason"]), (&json!(null), &json!("invalid_line")), "{refused}");
    assert_eq!(d.operator("checkpoint", json!({}))["ok"], true, "the service outlives the closed agent stream");
    d.stop();
}

/// Public wire 3 (DESIGN.md §8.5.1 A87) on an in-process supervisor around a real host that
/// negotiated private wire 3. The seed and candidates are built by the worker binary directly, as
/// in the host tests; the confined build path is not under test here.
mod wire3 {
    use super::*;
    use std::io::{self, BufRead, BufReader, Read, Write};
    use std::os::unix::net::UnixStream;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::Arc;

    use zorn_cli::managed_build::Profile;
    use zorn_cli::managed_host::{ManagedHost, NativeSeed};
    use zorn_cli::managed_ledger::{Identity, Publication};
    use zorn_cli::managed_service::Daemon;
    use zorn_cli::managed_transfer::{Artifact, CHUNK_MAX, Call, Chunk, Client, Kind, REQUEST_LIMIT, receive_file, send_file};
    use zorn_cli::managed_transfer_store::Budgets;
    use zorn_cli::managed_wire::{Endpoint, Hash, RESPONSE_FRAME_LIMIT, Receipt, RpcError, SourceResult, SubmitParams, VerifyResult};
    use serde_json::Value;

    const CELL: &str = "counter";

    fn host_binary() -> PathBuf {
        let host = std::env::var_os("ZORN_HOST").filter(|p| !p.is_empty()).map(PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../runtime/build/zorn-host"));
        host.canonicalize().unwrap_or_else(|e| panic!("{}: {e}; run make -C runtime all first", host.display()))
    }

    /// Another test thread that forks may briefly hold a copy of a fresh root lock (tk-7bac92).
    fn settled<T>(open: impl Fn() -> io::Result<T>) -> io::Result<T> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match open() {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && e.get_ref().is_none() && Instant::now() < deadline =>
                    thread::sleep(Duration::from_millis(1)),
                result => return result,
            }
        }
    }

    fn worker(f: &Fixture, name: &str, job: Value) -> (Value, PathBuf) {
        let dir = f.path(name);
        DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_zorn-build-worker")).current_dir(&dir)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        serde_json::to_writer(child.stdin.take().unwrap(), &job).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{}: {} {}", out.status, String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(reply["ok"], true, "{reply}");
        let bundle = dir.join("candidate.zornbundle");
        let manifest: Value = serde_json::from_slice(&fs::read(bundle.join("manifest.json")).unwrap()).unwrap();
        (reply["result"].clone(), bundle.join(manifest["binary"].as_str().unwrap()))
    }

    /// A supervisor on a freshly bootstrapped wire 3 store `name` (scratch under `name-run`).
    fn service(f: &Fixture, name: &str, seed: &str, budgets: Budgets, worker_negotiated: bool) -> Arc<Daemon> {
        let (facts, binary) = worker(f, &format!("{name}-seed"), json!({"kind":"seed", "granted":[], "source":seed, "build":true}));
        let text = Artifact::of(seed.as_bytes());
        let source = f.path(&format!("{name}.input.zorn"));
        fs::write(&source, seed).unwrap();
        let seed = NativeSeed {
            source: Arc::new(fs::File::open(source).unwrap()),
            identity: Identity {
                cell: facts["cell"].as_str().unwrap().into(),
                seed_hash: facts["ir_hash"].as_str().unwrap().parse().unwrap(),
                seed_grants: vec![],
                seed_source_length: Some(text.length),
                seed_source_hash: Some(text.sha256),
            },
            artifact: Artifact::of_file(&fs::File::open(&binary).unwrap()).unwrap(),
            native: Arc::new(fs::File::open(&binary).unwrap()),
        };
        let (store, run) = (f.path(name), f.path(&format!("{name}-run")));
        DirBuilder::new().mode(0o700).create(&store).unwrap();
        let host = settled(|| ManagedHost::open_wire3(&host_binary(), &store, &run, CELL, Some(seed.clone()), Instant::now)).unwrap();
        let profile = Profile::system("/usr/bin/bwrap", "/nonexistent/runner", "/nonexistent/worker");
        Daemon::in_process(CELL, host, &run, profile, budgets, worker_negotiated).unwrap()
    }

    fn stream(d: &Arc<Daemon>, endpoint: Endpoint) -> UnixStream {
        let (client, server) = UnixStream::pair().unwrap();
        let d = Arc::clone(d);
        thread::spawn(move || d.serve(endpoint, server));
        client.set_read_timeout(Some(Duration::from_secs(120))).unwrap();
        client
    }

    fn negotiate(d: &Arc<Daemon>, endpoint: Endpoint) -> Client<UnixStream> {
        Client::negotiate(stream(d, endpoint), RESPONSE_FRAME_LIMIT).unwrap()
    }

    fn ok(c: &mut impl Call, method: &str, params: Value) -> Value {
        c.call_value(method, params).unwrap().unwrap_or_else(|e| panic!("{method}: {e:?}"))
    }

    fn refused(c: &mut impl Call, method: &str, params: Value) -> RpcError {
        match c.call_value(method, params).unwrap() {
            Ok(v) => panic!("{method} succeeded: {v}"),
            Err(e) => e,
        }
    }

    #[test]
    fn production_daemon_verifies_reviews_approves_and_restores_large_objects() {
        if !sandbox() { return; }
        let f = Fixture::new();
        let seed = COUNTER.replacen("/// ", &format!("/// {} ", "x".repeat(1 << 20)), 1);
        let seed_path = f.write("initial.zorn", &seed);
        let launch = |args: &[&str], env: &[(&str, &str)]| {
            launch_with_env(&f, CELL, "store", "run", args, env)
                .unwrap_or_else(|(e, status)| panic!("zornd failed ({status}): {e}"))
        };
        let mut d = launch(&["--initial", seed_path.to_str().unwrap()], &[
            ("ZORN_MANAGED_WIRE", "3"),
            ("ZORN_MANAGED_INDEX_MEMORY", "1048576"),
        ]);
        let mut agent = Client::negotiate(d.agent.get_ref().try_clone().unwrap(), RESPONSE_FRAME_LIMIT).unwrap();
        let mut operator = Client::negotiate(d.operator_stream().into_inner(), RESPONSE_FRAME_LIMIT).unwrap();
        let base = ok(&mut agent, "source_open", json!({}));
        let len = base["artifact"]["length"].as_u64().unwrap();
        assert!(len > 1 << 20);
        let mut canonical = Vec::new();
        read_range(&mut agent, &base["transfer_id"], 0, len, &mut canonical);
        assert_eq!(json!(Artifact::of(&canonical)), base["artifact"]);
        assert_eq!(canonical, seed.as_bytes());
        ok(&mut agent, "transfer_close", json!({"transfer_id": base["transfer_id"]}));

        let log_patch = LOG_PATCH.replacen("zorn_log_i64(s.count);", "if s.count == -1 { zorn_log_i64(s.count); }", 1);
        let patch = format!("{}// {}\r\n", log_patch.replace("{{ir_hash}}", base["ir_hash"].as_str().unwrap()),
            "é \\ \" ".repeat(174_764));
        assert!(patch.len() > 1 << 20);
        let artifact = Artifact::of(patch.as_bytes());
        let upload = |agent: &mut Client<UnixStream>| {
            let opened = ok(agent, "patch_open", json!({"base_commit": base["commit_id"], "base_ir_hash": base["ir_hash"], "patch": artifact}));
            let id = opened["transfer_id"].clone();
            let mut offset = 0;
            for chunk in patch.as_bytes().chunks(CHUNK_MAX as usize) {
                offset = put(agent, &id, offset, chunk).unwrap();
            }
            assert_eq!(offset, artifact.length);
            assert_eq!(ok(agent, "put_seal", json!({"transfer_id": id}))["artifact"], json!(artifact));
            id
        };
        let original = ok(&mut agent, "inspect", json!({}));
        let transfer = upload(&mut agent);
        let before = f.ledger("store");
        let verified = ok(&mut agent, "verify", json!({"transfer_id": transfer}));
        assert_eq!(verified["added_caps"], json!(["log"]));
        assert_eq!(f.ledger("store"), before);
        let nonce = "1".repeat(32);
        let denied = ok(&mut agent, "submit", json!({"transfer_id": transfer, "nonce": "0".repeat(32)}));
        assert_eq!(ok(&mut operator, "deny", json!({"proposal_id": denied["proposal_id"]}))["status"], "denied");
        assert_eq!(ok(&mut agent, "inspect", json!({})), original);

        let pending = ok(&mut agent, "submit", json!({"transfer_id": transfer, "nonce": nonce}));
        assert_eq!(pending["status"], "pending");
        let proposal_id = pending["proposal_id"].clone();
        assert_eq!(ok(&mut agent, "submit", json!({"transfer_id": transfer, "nonce": nonce})), pending);
        ok(&mut agent, "transfer_close", json!({"transfer_id": transfer}));
        let review = ok(&mut operator, "review_open", json!({"proposal_id": proposal_id}));
        assert_eq!(review["approval"]["patch"], json!(artifact));
        assert_eq!(review["approval"]["candidate_ir_hash"], verified["ir_hash"]);
        let mut bytes = Vec::new();
        read_range(&mut operator, &review["transfer_id"], 0, artifact.length, &mut bytes);
        assert_eq!(bytes, patch.as_bytes());
        assert_eq!(refused(&mut agent, "approve", json!({"approval": review["approval"]})).code, "E_UNKNOWN_METHOD");
        let mut wrong = review["approval"].clone();
        wrong["patch"]["length"] = json!(artifact.length + 1);
        assert_eq!(reason(&refused(&mut operator, "approve", json!({"approval": wrong}))),
            ("E_BAD_REQUEST", "approval_mismatch"));
        let full = refused(&mut operator, "approve", json!({"approval": review["approval"]}));
        assert_eq!(reason(&full), ("E_TRANSFER_LIMIT", "memory"));
        assert_eq!(ok(&mut agent, "proposal", json!({"proposal_id": proposal_id})), pending);
        assert_eq!(ok(&mut agent, "inspect", json!({})), original);
        assert_eq!(error_code(&d.operator("review", json!({"proposal_id": proposal_id}))), "E_PROTOCOL_VERSION");

        drop((agent, operator));
        d.stop();
        // Reopening a marked store negotiates wire 3 without needing the original launcher flag.
        let d = launch(&[], &[]);
        let mut agent = Client::negotiate(d.agent.get_ref().try_clone().unwrap(), RESPONSE_FRAME_LIMIT).unwrap();
        let mut operator = Client::negotiate(d.operator_stream().into_inner(), RESPONSE_FRAME_LIMIT).unwrap();
        assert_eq!(ok(&mut agent, "proposal", json!({"proposal_id": proposal_id})), pending);
        let committed = ok(&mut operator, "approve", json!({"approval": review["approval"]}));
        assert_eq!(committed["status"], "committed");
        assert_eq!(ok(&mut agent, "inspect", json!({}))["granted"], json!(["log"]));
        let current = ok(&mut agent, "source_open", json!({}));
        assert_eq!(current["commit_id"], committed["commit_id"]);
        assert_eq!(current["ir_hash"], verified["ir_hash"]);
        let mut after = Vec::new();
        read_range(&mut agent, &current["transfer_id"], 0, current["artifact"]["length"].as_u64().unwrap(), &mut after);
        assert_eq!(json!(Artifact::of(&after)), current["artifact"]);

        let retried = upload(&mut agent);
        let stale = refused(&mut agent, "verify", json!({"transfer_id": retried}));
        assert_eq!(stale.code, "E_PATCH_STALE_BASE");
        assert_eq!(stale.details["commit_id"], committed["commit_id"]);
        assert_eq!(ok(&mut agent, "submit", json!({"transfer_id": retried, "nonce": nonce})), committed);
        let note = format!("managed:{}", proposal_id.as_str().unwrap());
        let history = records(&f.journal("store"));
        let commits: Vec<_> = history.iter().filter(|row| row["note"] == note && row["type"] == "commit").collect();
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0]["parent"], base["commit_id"]);
        assert_eq!(commits[0]["seq"], committed["commit_id"]);
        drop((agent, operator));
        d.stop();

        let d = launch(&[], &[]);
        let mut agent = Client::negotiate(d.agent.get_ref().try_clone().unwrap(), RESPONSE_FRAME_LIMIT).unwrap();
        assert_eq!(ok(&mut agent, "proposal", json!({"proposal_id": proposal_id})), committed);
        let restored = ok(&mut agent, "source_open", json!({}));
        for field in ["commit_id", "ir_hash", "artifact"] {
            assert_eq!(restored[field], current[field]);
        }
        let mut bytes = Vec::new();
        read_range(&mut agent, &restored["transfer_id"], 0, restored["artifact"]["length"].as_u64().unwrap(), &mut bytes);
        assert_eq!(bytes, after);
        assert_eq!(ok(&mut agent, "inspect", json!({}))["granted"], json!(["log"]));
        // A wire 2 patch can still verify against a large base.
        drop(agent);
        d.stop();
        let mut d = launch(&[], &[]);
        let params = json!({"base_commit": restored["commit_id"], "base_ir_hash": restored["ir_hash"],
            "source": STEP3.replace("{{ir_hash}}", restored["ir_hash"].as_str().unwrap())});
        assert_eq!(error_code(&d.agent("source", json!({}))), "E_PROTOCOL_VERSION");
        let checked = d.ok("verify", params.clone());
        assert_ne!(checked["ir_hash"], restored["ir_hash"]);
        let mut submit = params;
        submit["nonce"] = json!("2".repeat(32));
        assert_eq!(d.ok("submit", submit)["status"], "committed");
        d.stop();
    }

    fn reason(e: &RpcError) -> (&str, &str) {
        (e.code.as_str(), e.details.get("reason").or(e.details.get("resource")).and_then(Value::as_str).unwrap_or(""))
    }

    fn read_range(c: &mut impl Call, id: &Value, from: u64, to: u64, out: &mut Vec<u8>) {
        let mut offset = from;
        while offset < to {
            let n = (to - offset).min(CHUNK_MAX);
            let chunk: Chunk = serde_json::from_value(ok(c, "get_chunk", json!({"transfer_id": id, "offset": offset, "length": n}))).unwrap();
            assert_eq!((chunk.offset, chunk.length), (offset, n));
            out.extend_from_slice(&chunk.decode().unwrap());
            offset += n;
        }
    }

    fn put(c: &mut impl Call, id: &Value, offset: u64, bytes: &[u8]) -> Result<u64, RpcError> {
        c.call_value("put_chunk", json!({"transfer_id": id, "chunk": Chunk::new(offset, bytes)})).unwrap()
            .map(|v| v["next_offset"].as_u64().unwrap())
    }

    /// Commit `template` on the current head directly through the host, as the lifecycle does.
    fn commit(f: &Fixture, d: &Daemon, base: &SourceResult, template: &str, nonce: &str) -> SourceResult {
        let patch = template.replace("{{ir_hash}}", base.ir_hash.as_str());
        let (built, binary) = worker(f, &format!("patch-{nonce}"), json!({"kind":"patch", "base_source":base.text,
            "base_ir_hash":base.ir_hash, "granted":[], "source":patch, "build":true}));
        let artifact = Artifact::of_file(&fs::File::open(&binary).unwrap()).unwrap();
        let checked = VerifyResult { ir_hash: built["ir_hash"].as_str().unwrap().parse().unwrap(), added_caps: vec![] };
        let proposal = SubmitParams { base_commit: base.commit_id, base_ir_hash: base.ir_hash.clone(), source: patch,
            nonce: nonce.repeat(32).parse().unwrap() };
        let id = proposal.proposal_id(CELL);
        d.with_host(|h| {
            let code = h.prepare_code(&fs::File::open(&binary).unwrap(), &artifact).unwrap().unwrap();
            assert!(matches!(h.ledger().submit(&proposal, checked.clone()).unwrap(), Publication::Recorded(Receipt::Dispatching { .. })));
            let done = h.patch_prepared(&code, &id, base.commit_id, &base.ir_hash, &checked.ir_hash, &[]).unwrap().unwrap();
            h.ledger().finish(Receipt::Committed { proposal_id: id.clone(), commit_id: done.commit_id, generation: done.new_gen }).unwrap();
            h.source().unwrap()
        }).unwrap()
    }

    fn head(d: &Daemon) -> SourceResult {
        d.with_host(|h| h.source().unwrap()).unwrap()
    }

    /// The counter seed with a long doc comment whose multibyte scalars the canonical text keeps.
    fn commented_seed() -> String {
        let note = "/// Zähler 𐐷 — café\n".repeat(6000);
        COUNTER.replacen("/// Persistent state", &format!("{note}/// Persistent state"), 1)
    }

    #[test]
    fn source_handle_serves_its_pinned_generation_across_a_commit() {
        let f = Fixture::new();
        let d = service(&f, "store", &commented_seed(), Budgets::default(), true);
        assert!(d.wire3());
        let base = head(&d);
        let mut agent = negotiate(&d, Endpoint::Agent);
        let nav_base = ok(&mut agent, "navigation_base", json!({}))["base"].clone();
        assert_eq!((nav_base["commit_id"].as_u64(), nav_base["ir_hash"].as_str()),
            (Some(base.commit_id), Some(base.ir_hash.as_str())));
        let opened = ok(&mut agent, "source_open", json!({}));
        let id = opened["transfer_id"].clone();
        let artifact: Artifact = serde_json::from_value(opened["artifact"].clone()).unwrap();
        assert_eq!((opened["commit_id"].as_u64(), opened["ir_hash"].as_str()), (Some(base.commit_id), Some(base.ir_hash.as_str())));
        assert_eq!(artifact, Artifact::of(base.text.as_bytes()));
        assert!(artifact.length > 2 * CHUNK_MAX, "{}", artifact.length);

        // Stop the first read inside a four-byte scalar, then publish a new generation.
        let split = (base.text.find('𐐷').expect("canonical text keeps the doc comment") + 2) as u64;
        let mut bytes = Vec::new();
        read_range(&mut agent, &id, 0, split, &mut bytes);
        let next = commit(&f, &d, &base, STEP3, "a");
        assert!(next.commit_id > base.commit_id && next.ir_hash != base.ir_hash);
        read_range(&mut agent, &id, split, artifact.length, &mut bytes);
        assert_eq!(bytes, base.text.as_bytes(), "the handle serves the generation it pinned");
        let mut again = Vec::new();
        read_range(&mut agent, &id, split - 2, split + 2, &mut again);
        assert_eq!(again, &bytes[split as usize - 2..split as usize + 2], "chunks repeat in any order");

        for (offset, length) in [(artifact.length, 1), (artifact.length - 1, 2), (0, 0), (0, CHUNK_MAX + 1), (u64::MAX, 2)] {
            let e = refused(&mut agent, "get_chunk", json!({"transfer_id": id, "offset": offset, "length": length}));
            assert_eq!(reason(&e), ("E_TRANSFER_STATE", "range"), "{offset} {length}");
        }
        assert_eq!(reason(&refused(&mut agent, "put_chunk", json!({"transfer_id": id, "chunk": Chunk::new(0, b"x")}))),
            ("E_TRANSFER_STATE", "wrong_direction"));
        assert_eq!(refused(&mut agent, "get_chunk", json!({"transfer_id": id, "offset": -1, "length": 1})).code, "E_BAD_REQUEST");
        assert_eq!(refused(&mut agent, "get_chunk", json!({"transfer_id": id, "offset": 1.0, "length": 1})).code, "E_BAD_REQUEST");

        // A fresh open pins the new head; the operator cannot use an agent handle.
        let fresh = ok(&mut agent, "source_open", json!({}));
        assert_eq!((fresh["commit_id"].as_u64(), fresh["ir_hash"].as_str()), (Some(next.commit_id), Some(next.ir_hash.as_str())));
        assert_eq!(serde_json::from_value::<Artifact>(fresh["artifact"].clone()).unwrap(), Artifact::of(next.text.as_bytes()));
        let mut operator = negotiate(&d, Endpoint::Operator);
        let foreign = refused(&mut operator, "get_chunk", json!({"transfer_id": id, "offset": 0, "length": 1}));
        assert_eq!(reason(&foreign), ("E_TRANSFER_STATE", "unknown_transfer"));
        ok(&mut operator, "transfer_close", json!({"transfer_id": id}));
        for _ in 0..2 {
            assert_eq!(ok(&mut agent, "transfer_close", json!({"transfer_id": id})), json!({}));
        }
        assert_eq!(reason(&refused(&mut agent, "get_chunk", json!({"transfer_id": id, "offset": 0, "length": 1}))),
            ("E_TRANSFER_STATE", "unknown_transfer"));
        ok(&mut agent, "transfer_close", json!({"transfer_id": fresh["transfer_id"]}));
        assert_eq!(d.transfers().usage(), (0, 0));
        assert_eq!(fs::read_dir(f.path("store-run/transfers")).unwrap().count(), 0);
    }

    #[test]
    fn navigation_pins_wire3_generations_and_relaunched_host() {
        let f = Fixture::new();
        let d = service(&f, "store", COUNTER, Budgets::default(), true);
        let first = head(&d);
        let mut agent = negotiate(&d, Endpoint::Agent);
        let mut operator = negotiate(&d, Endpoint::Operator);
        let base = ok(&mut agent, "navigation_base", json!({}))["base"].clone();
        assert_eq!((base["commit_id"].as_u64(), base["ir_hash"].as_str()),
            (Some(first.commit_id), Some(first.ir_hash.as_str())));
        let found = ok(&mut agent, "navigate", nav(&base, json!({"kind": "symbols", "name": "step"})));
        assert_eq!((&found["status"], &found["total"], &found["base"]), (&json!("ok"), &json!(1), &base));
        assert_eq!(found["items"][0]["def"], function("counter.step"));
        let span = &found["items"][0]["span"];
        let expected = &first.text[span[0].as_u64().unwrap() as usize..span[1].as_u64().unwrap() as usize];
        let (mut text, mut offset, mut pages) = (String::new(), json!(0), 0);
        while !offset.is_null() {
            let mut request = nav(&base, json!({"kind": "snippet", "def": function("counter.step")}));
            request["offset"] = offset;
            request["limit"] = json!(16);
            let page = ok(&mut agent, "navigate", request);
            assert_eq!(page["base"], base);
            text.push_str(page["text"].as_str().unwrap());
            offset = page["next_offset"].clone();
            pages += 1;
        }
        assert_eq!(text, expected);
        assert!(pages > 2);

        let denied = refused(&mut agent, "navigate", nav(&base, json!({"kind": "visible_objects", "frame": {"window": "w", "present": 1}})));
        assert_eq!(denied.code, "E_NAVIGATION_DENIED");
        assert!(denied.details.get("actual").is_none());
        assert_eq!(refused(&mut operator, "navigation_base", json!({})).code, "E_UNKNOWN_METHOD");
        assert_eq!(refused(&mut agent, "source_open", json!({"format": "ir"})).code, "E_BAD_REQUEST");

        let changed = commit(&f, &d, &first, STEP3, "a");
        let next = ok(&mut agent, "navigation_base", json!({}))["base"].clone();
        assert_eq!((next["commit_id"].as_u64(), next["ir_hash"].as_str()),
            (Some(changed.commit_id), Some(changed.ir_hash.as_str())));
        assert_ne!(next["ir_hash"], base["ir_hash"]);
        assert_eq!(next["target"], base["target"]);
        let stale = refused(&mut agent, "navigate", nav(&base, json!({"kind": "symbols", "name": "step"})));
        assert_eq!(stale.code, "E_NAVIGATION_STALE_BASE");
        assert_eq!((&stale.details["expected"], &stale.details["actual"]), (&base, &next));
        let snippet = ok(&mut agent, "navigate", nav(&next, json!({"kind": "snippet", "def": function("counter.step")})));
        assert_eq!(snippet["base"], next);
        assert!(snippet["text"].as_str().unwrap().contains("s.count + 3"));

        let state_hash = d.with_host(|h| h.inspect().unwrap().state_type_hash.unwrap()).unwrap();
        let reset = commit(&f, &d, &changed, &RESET.replace("{{type_hash:CounterState}}", state_hash.as_str()), "b");
        let repaired = ok(&mut agent, "navigation_base", json!({}))["base"].clone();
        assert_eq!((repaired["commit_id"].as_u64(), repaired["ir_hash"].as_str()),
            (Some(reset.commit_id), Some(reset.ir_hash.as_str())));
        assert_ne!(repaired["commit_id"], next["commit_id"]);
        assert_eq!(repaired["ir_hash"], next["ir_hash"]);
        let stale = refused(&mut agent, "navigate", nav(&next, json!({"kind": "symbols", "name": "step"})));
        assert_eq!(stale.code, "E_NAVIGATION_STALE_BASE");
        assert_eq!((&stale.details["expected"], &stale.details["actual"]), (&next, &repaired));
        assert_eq!(ok(&mut agent, "navigate", nav(&repaired, json!({"kind": "symbols", "name": "step"})))["base"], repaired);

        drop((agent, operator));
        let weak = Arc::downgrade(&d);
        drop(d);
        let deadline = Instant::now() + Duration::from_secs(10);
        while weak.upgrade().is_some() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(1));
        }
        assert!(weak.upgrade().is_none(), "stream threads did not release the supervisor");
        let (store, run) = (f.path("store"), f.path("store-run"));
        let host = settled(|| ManagedHost::open_wire3(&host_binary(), &store, &run, CELL, None, Instant::now)).unwrap();
        let profile = Profile::system("/usr/bin/bwrap", "/nonexistent/runner", "/nonexistent/worker");
        let d = Daemon::in_process(CELL, host, &run, profile, Budgets::default(), true).unwrap();
        let mut agent = negotiate(&d, Endpoint::Agent);
        let relaunched = ok(&mut agent, "navigation_base", json!({}))["base"].clone();
        assert_eq!((&relaunched["commit_id"], &relaunched["ir_hash"]), (&repaired["commit_id"], &repaired["ir_hash"]));
        assert_ne!(relaunched["target"], repaired["target"]);
        let stale = refused(&mut agent, "navigate", nav(&repaired, json!({"kind": "symbols", "name": "step"})));
        assert_eq!(stale.code, "E_NAVIGATION_STALE_BASE");
        assert_eq!((&stale.details["expected"], &stale.details["actual"]), (&repaired, &relaunched));
        let found = ok(&mut agent, "navigate", nav(&relaunched, json!({"kind": "symbols", "name": "step"})));
        assert_eq!((&found["base"], &found["items"][0]["def"]), (&relaunched, &function("counter.step")));
    }

    #[test]
    fn navigation_indexes_ir_larger_than_a_private_frame() {
        let f = Fixture::new();
        let seed = COUNTER.replacen("/// Persistent state", &format!("/// {}\n/// Persistent state", "x".repeat((16 << 20) + 4096)), 1);
        let mut ctx = zorn_cli::output::Ctx::new(true, None);
        let ast = zorn_cli::pipeline::parse_bytes(&mut ctx, seed.as_bytes(), "<seed>").unwrap();
        let ir = zorn_cli::pipeline::check(&mut ctx, ast).unwrap();
        let finalized = zorn_cli::pipeline::finalize(&ir).unwrap();
        assert!(finalized.ir_json.len() > 16 << 20);
        let ir_hash = finalized.ir_hash.clone();
        drop((finalized, ir));

        struct Pipe(std::process::ChildStdin, std::process::ChildStdout);
        impl Read for Pipe {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> { self.1.read(buf) }
        }
        impl Write for Pipe {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> { self.0.write(buf) }
            fn flush(&mut self) -> io::Result<()> { self.0.flush() }
        }
        let work = f.path("large-worker");
        DirBuilder::new().mode(0o700).create(&work).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_zorn-build-worker")).arg("--wire3").current_dir(&work)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let mut worker = Client::negotiate(Pipe(child.stdin.take().unwrap(), child.stdout.take().unwrap()), RESPONSE_FRAME_LIMIT).unwrap();
        let source_path = f.path("large.zorn");
        fs::write(&source_path, &seed).unwrap();
        let source = fs::File::open(source_path).unwrap();
        let source_artifact = Artifact::of_file(&source).unwrap();
        let opened = ok(&mut worker, "job_open", json!({"kind":"seed", "seed":source_artifact, "granted":[], "build":true}));
        send_file(&mut worker, &serde_json::from_value(opened["seed"].clone()).unwrap(), &source, &source_artifact).unwrap();
        let built = ok(&mut worker, "job_finish", json!({}));
        assert_eq!(built["ir_hash"], ir_hash);
        let native_artifact: Artifact = serde_json::from_value(built["native"]["artifact"].clone()).unwrap();
        let native = fs::OpenOptions::new().read(true).write(true).create_new(true).open(f.path("large.so")).unwrap();
        receive_file(&mut worker, &serde_json::from_value(built["native"]["transfer_id"].clone()).unwrap(),
            &native_artifact, Kind::Binary, &native).unwrap();
        ok(&mut worker, "transfer_close", json!({"transfer_id": built["native"]["transfer_id"]}));
        worker.close();
        assert!(child.wait().unwrap().success());
        let seed = NativeSeed {
            source: Arc::new(source),
            identity: Identity {
                cell: CELL.into(),
                seed_hash: ir_hash.parse().unwrap(),
                seed_grants: vec![],
                seed_source_length: Some(source_artifact.length),
                seed_source_hash: Some(source_artifact.sha256),
            },
            artifact: native_artifact,
            native: Arc::new(native),
        };
        let (store, run) = (f.path("store"), f.path("store-run"));
        DirBuilder::new().mode(0o700).create(&store).unwrap();
        let host = settled(|| ManagedHost::open_wire3(&host_binary(), &store, &run, CELL, Some(seed.clone()), Instant::now)).unwrap();
        let profile = Profile::system("/usr/bin/bwrap", "/nonexistent/runner", "/nonexistent/worker");
        let d = Daemon::in_process(CELL, host, &run, profile, Budgets::default(), true).unwrap();
        let mut agent = negotiate(&d, Endpoint::Agent);
        let base = ok(&mut agent, "navigation_base", json!({}))["base"].clone();
        let inspect = ok(&mut agent, "inspect", json!({}));
        assert_eq!((&base["commit_id"], &base["ir_hash"]), (&inspect["commit_id"], &json!(ir_hash)));
        let found = ok(&mut agent, "navigate", nav(&base, json!({"kind": "symbols", "name": "step"})));
        assert_eq!((&found["status"], &found["total"], &found["base"]), (&json!("ok"), &json!(1), &base));
        assert_eq!(found["items"][0]["def"], function("counter.step"));
        let snippet = ok(&mut agent, "navigate", nav(&base, json!({"kind": "snippet", "def": function("counter.step")})));
        assert_eq!(snippet["base"], base);
        assert!(snippet["text"].as_str().unwrap().contains("s.count + s.step_size"));
    }

    #[test]
    fn a_large_patch_uploads_in_bounded_frames_and_sealing_publishes_nothing() {
        let f = Fixture::new();
        let d = service(&f, "store", COUNTER, Budgets { storage: 20 << 20, in_flight: 3, ..Budgets::default() }, true);
        let base = head(&d);
        let mut text = format!("patch counter base #{} {{\n", base.ir_hash);
        while text.len() <= (16 << 20) + 4096 {
            text.push_str("    // Zähler 𐐷 café\n");
        }
        text.push_str("}\n");
        let bytes = text.as_bytes();
        let artifact = Artifact::of(bytes);
        let len = artifact.length;
        let mut agent = negotiate(&d, Endpoint::Agent);
        let opened = ok(&mut agent, "patch_open", json!({"base_commit": base.commit_id, "base_ir_hash": base.ir_hash, "patch": artifact}));
        let id = opened["transfer_id"].clone();
        let other = Artifact::of(&vec![b'a'; 4 << 20]);
        let full = refused(&mut agent, "patch_open", json!({"base_commit": 1, "base_ir_hash": base.ir_hash, "patch": other}));
        assert_eq!((reason(&full), &full.details["limit"]), (("E_TRANSFER_LIMIT", "storage"), &json!(20 << 20)));

        // Every frame stays far below the managed request ceiling.
        let frame = serde_json::to_vec(&json!({"v":3, "id":"r1", "method":"put_chunk",
            "params": {"transfer_id": id, "chunk": Chunk::new(0, &bytes[..CHUNK_MAX as usize])}})).unwrap();
        assert!(frame.len() < REQUEST_LIMIT / 8, "{}", frame.len());
        let gap = put(&mut agent, &id, CHUNK_MAX, &bytes[CHUNK_MAX as usize..2 * CHUNK_MAX as usize]).unwrap_err();
        assert_eq!((reason(&gap), &gap.details["next_offset"]), (("E_TRANSFER_STATE", "range"), &json!(0)));

        let half = len / 2;
        let mut offset = 0u64;
        while offset < half {
            let n = (half - offset).min(CHUNK_MAX);
            // Odd chunk sizes split multibyte scalars at most boundaries.
            let n = if n == CHUNK_MAX { n - 1 } else { n };
            assert_eq!(put(&mut agent, &id, offset, &bytes[offset as usize..(offset + n) as usize]).unwrap(), offset + n);
            offset += n;
        }
        let at = offset as usize;
        assert_eq!(put(&mut agent, &id, offset - 5, &bytes[at - 5..at]).unwrap(), offset, "identical duplicate");
        let conflict = put(&mut agent, &id, offset - 5, b"xxxxx").unwrap_err();
        assert_eq!((reason(&conflict), &conflict.details["next_offset"]), (("E_TRANSFER_STATE", "conflict"), &json!(offset)));
        let overlap = put(&mut agent, &id, offset - 1, &bytes[at - 1..at + 9]).unwrap_err();
        assert_eq!(reason(&overlap), ("E_TRANSFER_STATE", "range"));
        let early = refused(&mut agent, "put_seal", json!({"transfer_id": id}));
        assert_eq!((reason(&early), &early.details["next_offset"]), (("E_TRANSFER_STATE", "incomplete"), &json!(offset)));
        let mut bad = Chunk::new(offset, &bytes[at..at + 3]);
        bad.data.insert(0, ' ');
        assert_eq!(reason(&refused(&mut agent, "put_chunk", json!({"transfer_id": id, "chunk": bad}))).0, "E_TRANSFER_INVALID");

        // A dropped connection resumes at the accepted prefix on a new stream of the same role.
        drop(agent);
        let mut agent = negotiate(&d, Endpoint::Agent);
        assert_eq!(ok(&mut agent, "put_status", json!({"transfer_id": id})), json!({"next_offset": offset, "sealed": false}));
        let mut operator = negotiate(&d, Endpoint::Operator);
        assert_eq!(reason(&refused(&mut operator, "put_status", json!({"transfer_id": id}))), ("E_TRANSFER_STATE", "unknown_transfer"));
        while offset < len {
            let n = (len - offset).min(CHUNK_MAX);
            offset = put(&mut agent, &id, offset, &bytes[offset as usize..(offset + n) as usize]).unwrap();
        }
        let sealed = ok(&mut agent, "put_seal", json!({"transfer_id": id}));
        assert_eq!(sealed, json!({"artifact": artifact}));
        assert_eq!(ok(&mut agent, "put_seal", json!({"transfer_id": id})), sealed);
        assert_eq!(reason(&put(&mut agent, &id, 0, &bytes[..1]).unwrap_err()), ("E_TRANSFER_STATE", "sealed"));
        assert_eq!(reason(&refused(&mut agent, "get_chunk", json!({"transfer_id": id, "offset": 0, "length": 1}))),
            ("E_TRANSFER_STATE", "wrong_direction"));
        let staged: Vec<_> = fs::read_dir(f.path("store-run/transfers")).unwrap().map(|e| e.unwrap().path()).collect();
        assert_eq!(staged.len(), 1);
        assert_eq!(fs::read(&staged[0]).unwrap(), bytes, "exact staged bytes");

        // Sealing is not a submission: no intent, decision, dispatch or new generation.
        let (now, pending, dispatching) = d.with_host(|h| {
            (h.source().unwrap(), h.ledger().pending().unwrap().cloned(), h.ledger().dispatching().unwrap().cloned())
        }).unwrap();
        assert_eq!((now, pending, dispatching), (base, None, None));
        ok(&mut agent, "transfer_close", json!({"transfer_id": id}));
        assert_eq!(d.transfers().usage(), (0, 0));
        assert_eq!(fs::read_dir(f.path("store-run/transfers")).unwrap().count(), 0, "staging removed");
    }

    #[test]
    fn abandoned_transfers_expire_and_return_their_budget() {
        let f = Fixture::new();
        let budgets = Budgets { storage: 1 << 20, in_flight: 2, idle: Duration::from_millis(400), lifetime: Duration::from_secs(60) };
        let d = service(&f, "store", COUNTER, budgets, true);
        let base = head(&d);
        let text = b"patch body that is never finished\n";
        let mut agent = negotiate(&d, Endpoint::Agent);
        let up = ok(&mut agent, "patch_open", json!({"base_commit": base.commit_id, "base_ir_hash": base.ir_hash, "patch": Artifact::of(text)}));
        put(&mut agent, &up["transfer_id"], 0, &text[..7]).unwrap();
        drop(agent);
        let mut agent = negotiate(&d, Endpoint::Agent);
        let read = ok(&mut agent, "source_open", json!({}));
        let busy = refused(&mut agent, "source_open", json!({}));
        assert_eq!((reason(&busy), &busy.details["limit"]), (("E_TRANSFER_LIMIT", "in_flight"), &json!(2)));
        assert_eq!(d.transfers().usage().0, 2);
        thread::sleep(Duration::from_millis(600));
        d.transfers().sweep();
        assert_eq!(d.transfers().usage(), (0, 0));
        assert_eq!(fs::read_dir(f.path("store-run/transfers")).unwrap().count(), 0);
        for id in [&up["transfer_id"], &read["transfer_id"]] {
            assert_eq!(reason(&refused(&mut agent, "put_status", json!({"transfer_id": id}))).1, "unknown_transfer");
        }
        // The released budget admits new work; the head never moved.
        ok(&mut agent, "source_open", json!({}));
        assert_eq!(head(&d), base);
    }

    #[test]
    fn review_open_binds_the_persisted_patch_and_reading_decides_nothing() {
        let f = Fixture::new();
        let d = service(&f, "store", COUNTER, Budgets::default(), true);
        let base = head(&d);
        let source = format!("{}// Zähler 𐐷\n", LOG_PATCH.replace("{{ir_hash}}", base.ir_hash.as_str()));
        let proposal = SubmitParams { base_commit: base.commit_id, base_ir_hash: base.ir_hash.clone(), source: source.clone(),
            nonce: "c".repeat(32).parse().unwrap() };
        let id = proposal.proposal_id(CELL);
        let candidate: Hash = "e".repeat(64).parse().unwrap();
        let checked = VerifyResult { ir_hash: candidate.clone(), added_caps: vec!["log".into()] };
        let published = d.with_host(|h| h.ledger().submit(&proposal, checked).unwrap()).unwrap();
        assert_eq!(published, Publication::Recorded(Receipt::Pending { proposal_id: id.clone() }));

        let mut operator = negotiate(&d, Endpoint::Operator);
        let review = ok(&mut operator, "review_open", json!({"proposal_id": id}));
        let artifact = Artifact::of(source.as_bytes());
        assert_eq!(review["cell"], CELL);
        assert_eq!(review["decision"], "pending");
        assert_eq!(review["receipt"], json!({"status": "pending", "proposal_id": id}));
        assert_eq!(review["approval"], json!({"proposal_id": id, "base_commit": base.commit_id, "base_ir_hash": base.ir_hash,
            "patch": artifact, "candidate_ir_hash": candidate, "added_caps": ["log"]}));
        let mut bytes = Vec::new();
        let split = (source.find('𐐷').unwrap() + 1) as u64;
        read_range(&mut operator, &review["transfer_id"], 0, split, &mut bytes);
        read_range(&mut operator, &review["transfer_id"], split, artifact.length, &mut bytes);
        assert_eq!(bytes, source.as_bytes());

        let unknown = refused(&mut operator, "review_open", json!({"proposal_id": "0".repeat(64)}));
        assert_eq!(reason(&unknown), ("E_BAD_REQUEST", "unknown_proposal"));
        let brief = ok(&mut operator, "checkpoint", json!({}));
        assert_eq!(brief.as_object().unwrap().keys().collect::<Vec<_>>(), ["bytes", "tick"]);

        // The agent has no review table entry and cannot read the operator's handle.
        let mut agent = negotiate(&d, Endpoint::Agent);
        assert_eq!(refused(&mut agent, "review_open", json!({"proposal_id": id})).code, "E_UNKNOWN_METHOD");
        let foreign = refused(&mut agent, "get_chunk", json!({"transfer_id": review["transfer_id"], "offset": 0, "length": 1}));
        assert_eq!(reason(&foreign), ("E_TRANSFER_STATE", "unknown_transfer"));
        assert_eq!(ok(&mut agent, "proposal", json!({"proposal_id": id})), json!({"status": "pending", "proposal_id": id}));
        assert_eq!(head(&d), base, "reading a review approves nothing");
        let denied = ok(&mut operator, "deny", json!({"proposal_id": id}));
        assert_eq!(denied["status"], "denied");
        ok(&mut operator, "transfer_close", json!({"transfer_id": review["transfer_id"]}));
        assert_eq!(d.transfers().usage(), (0, 0));
    }

    fn send(io: &mut BufReader<UnixStream>, frame: Value) -> Option<Value> {
        let mut bytes = serde_json::to_vec(&frame).unwrap();
        bytes.push(b'\n');
        io.get_mut().write_all(&bytes).ok()?;
        let mut line = String::new();
        (io.read_line(&mut line).unwrap() > 0).then(|| serde_json::from_str(&line).unwrap())
    }

    fn closed(io: &mut BufReader<UnixStream>) -> bool {
        let mut line = String::new();
        io.read_line(&mut line).unwrap() == 0
    }

    fn supported(reply: &Value) -> &Value {
        assert_eq!(reply["error"]["code"], "E_PROTOCOL_VERSION", "{reply}");
        &reply["error"]["details"]["supported"]
    }

    #[test]
    fn each_public_stream_selects_one_version() {
        let f = Fixture::new();
        let d = service(&f, "store", COUNTER, Budgets::default(), true);
        let raw = |endpoint| BufReader::new(stream(&d, endpoint));
        let negotiate_v = |versions: Value| json!({"v":2, "id":"n", "method":"negotiate", "params": {"versions": versions}});
        let inspect = |v: u64| json!({"v": v, "id": "i", "method": "inspect", "params": {}});

        let mut s = raw(Endpoint::Agent);
        assert_eq!(send(&mut s, negotiate_v(json!([2, 3]))).unwrap(), json!({"v":2, "id":"n", "ok":true, "result":{"version":2}}));
        assert_eq!(send(&mut s, inspect(2)).unwrap()["result"]["status"], "ready");
        let late = send(&mut s, inspect(3)).unwrap();
        assert_eq!(supported(&late), &json!([2]));
        assert!(closed(&mut s));

        let mut s = raw(Endpoint::Agent);
        assert_eq!(send(&mut s, inspect(2)).unwrap()["ok"], true, "an ordinary first request selects wire 2");
        assert_eq!(supported(&send(&mut s, negotiate_v(json!([3]))).unwrap()), &json!([2]));
        assert!(closed(&mut s));

        let mut s = raw(Endpoint::Operator);
        assert_eq!(supported(&send(&mut s, negotiate_v(json!([1, 4]))).unwrap()), &json!([3, 2]));
        assert!(closed(&mut s));
        let mut s = raw(Endpoint::Agent);
        assert_eq!(send(&mut s, inspect(3)).unwrap()["error"]["code"], "E_PROTOCOL_VERSION", "wire 3 before negotiation");
        assert!(closed(&mut s));
        let mut s = raw(Endpoint::Agent);
        assert_eq!(send(&mut s, negotiate_v(json!([3, 3]))).unwrap()["error"]["code"], "E_BAD_REQUEST");
        assert!(closed(&mut s));

        let mut s = raw(Endpoint::Agent);
        assert_eq!(send(&mut s, negotiate_v(json!([4, 3, 2]))).unwrap()["result"], json!({"version": 3}));
        let reply = send(&mut s, inspect(3)).unwrap();
        assert_eq!((&reply["v"], &reply["result"]["status"]), (&json!(3), &json!("ready")));
        for (method, params, code) in [
            ("source", json!({}), "E_UNKNOWN_METHOD"),
            ("review_open", json!({"proposal_id": "0".repeat(64)}), "E_UNKNOWN_METHOD"),
            ("verify", json!({"base_commit": 1, "base_ir_hash": "0".repeat(64), "source": "x"}), "E_BAD_REQUEST"),
            ("patch_open", json!({"base_commit": 1, "base_ir_hash": "0".repeat(64), "patch": {"length": 1, "sha256": "0".repeat(64), "x": 1}}), "E_BAD_REQUEST"),
            ("get_chunk", json!({"transfer_id": "ABC", "offset": 0, "length": 1}), "E_BAD_REQUEST"),
            ("put_status", json!({"transfer_id": "0".repeat(32)}), "E_TRANSFER_STATE"),
        ] {
            let reply = send(&mut s, json!({"v":3, "id":"m.1", "method": method, "params": params})).unwrap();
            assert_eq!((reply["id"].as_str(), reply["error"]["code"].as_str()), (Some("m.1"), Some(code)), "{method}: {reply}");
        }
        assert_eq!(supported(&send(&mut s, inspect(2)).unwrap()), &json!([3]));
        assert!(closed(&mut s));

        // An oversized wire 3 line has no trustworthy ID: the stream closes without a reply.
        let mut s = raw(Endpoint::Agent);
        send(&mut s, negotiate_v(json!([3]))).unwrap();
        let mut huge = format!(r#"{{"v":3,"id":"x","method":"inspect","params":{{"pad":"{}"}}}}"#, "a".repeat(REQUEST_LIMIT));
        huge.push('\n');
        let _ = s.get_mut().write_all(huge.as_bytes());
        assert!(closed(&mut s));

        // Without a negotiated startup worker the deployment stays legacy.
        let legacy = service(&f, "legacy", COUNTER, Budgets::default(), false);
        assert!(!legacy.wire3());
        let mut s = BufReader::new(stream(&legacy, Endpoint::Agent));
        assert_eq!(send(&mut s, negotiate_v(json!([3, 2]))).unwrap()["error"]["code"], "E_UNKNOWN_METHOD");
    }
}
