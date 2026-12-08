//! Proposal-scoped operator decisions through both zornd endpoints and the durable store.
#![cfg(target_os = "linux")]

#[path = "support/managed.rs"]
mod managed;

use std::sync::Barrier;
use std::thread;

use managed::*;
use serde_json::{Value, json};

const CELL: &str = "counter";
const STORE: &str = "store";
const RUN: &str = "run";

// Keep the state still between requests so a leaked migration or probation write is visible.
const SEED: &str = "struct CounterState { count: i64, step_size: i64 }
cell counter { state: CounterState; caps: []; }
fn counter.init() -> CounterState { return CounterState { count: 41, step_size: 1 }; }
fn counter.step(inout s: CounterState, dt: f64) -> void {}
";

const LOG: &str = r#"patch counter base #{{ir_hash}} {
    extern "C" fn zorn_log_i64(v: i64) caps [log] -> void;
    caps: [log];

    migrate CounterState#{{type_hash:CounterState}} -> CounterState (old) {
        return CounterState { count: 82, ..old };
    }

    // Log once, in probation.
    fn counter.step(inout s: CounterState, dt: f64) caps [log] -> void {
        if s.count == 82 {
            zorn_log_i64(s.count);
            s.count = 83;
        }
    }
}

"#;

const CLOCK: &str = r#"patch counter base #{{ir_hash}} {
    extern "C" fn zorn_clock_now_ns() caps [clock] -> u64;
    caps: [clock, log];
    fn counter.step(inout s: CounterState, dt: f64) caps [clock] -> void {
        if zorn_clock_now_ns() > 0u64 { s.count = 91; }
    }
}
"#;

const REPAIR: &str = "patch counter base #{{ir_hash}} {
    migrate CounterState#{{type_hash:CounterState}} -> CounterState (old) {
        return CounterState { count: 52, ..old };
    }
}
";

fn boot(f: &Fixture) -> Daemon {
    let seed = f.write("counter.zorn", SEED);
    start(f, CELL, STORE, RUN, &["--initial", seed.to_str().unwrap()])
}

fn target(id: &str) -> Value {
    json!({"proposal_id": id})
}

fn result(mut reply: Value) -> Value {
    assert_eq!(reply["ok"], true, "{reply}");
    reply["result"].take()
}

fn operator(d: &mut Daemon, method: &str, id: &str) -> Value {
    result(d.operator(method, target(id)))
}

fn assert_unknown(reply: &Value) {
    assert_eq!(error_code(reply), "E_BAD_REQUEST", "{reply}");
    assert_eq!(reply["error"]["details"]["reason"], "unknown_proposal", "{reply}");
}

fn submit_pending(d: &mut Daemon, proposal: &Value, id: &str) -> Value {
    let receipt = d.ok("submit", proposal.clone());
    assert_eq!(receipt, json!({"status": "pending", "proposal_id": id}));
    receipt
}

fn assert_live(d: &mut Daemon, commit: &Value, ir: &Value, grants: Value, count: i64) {
    let (active, hash, granted, _) = head(d);
    assert_eq!((&active, &hash, granted), (commit, ir, grants));
    assert_eq!(d.count(), count);
    assert_eq!(d.ok("state", json!({"path": "step_size"}))["value"], 1);
}

fn commits(f: &Fixture) -> Vec<Value> {
    records(&f.journal(STORE)).into_iter().filter(|r| r["type"] == "commit").collect()
}

fn assert_commit(f: &Fixture, receipt: &Value, base: &Value, ir: &Value, grants: Value) {
    assert_eq!(receipt["status"], "committed", "{receipt}");
    assert!(receipt["commit_id"].as_u64().unwrap() > base.as_u64().unwrap());
    let note = format!("managed:{}", receipt["proposal_id"].as_str().unwrap());
    let journal = commits(f);
    let applied = host_commit(&journal, &note).expect("host-authored commit for the exact proposal");
    assert_eq!(journal.last(), Some(applied));
    assert_eq!(journal.iter().filter(|r| r["note"] == note).count(), 1);
    let mut recorded: Vec<&str> = applied["grants"].as_array().unwrap().iter().map(|g| g.as_str().unwrap()).collect();
    recorded.sort_unstable();
    assert_eq!(json!(recorded), grants);
    assert_eq!((&applied["seq"], &applied["parent"], &applied["ir_hash"]), (&receipt["commit_id"], base, ir));
}

#[test]
fn exact_log_approval_survives_pending_and_committed_reopens() {
    if !sandbox() { return; }
    let mut f = Fixture::new();
    let mut d = boot(&f);
    let (root, ir, _, _) = head(&mut d);
    let root_commits = commits(&f);
    let log = d.proposal(&mut f, LOG);
    let id = proposal_id(&log, CELL);
    let verified = d.ok("verify", json!({
        "base_commit": log["base_commit"], "base_ir_hash": log["base_ir_hash"], "source": log["source"],
    }));
    assert_eq!(verified["added_caps"], json!(["log"]));
    let candidate = &verified["ir_hash"];
    assert_ne!(candidate, &ir);
    let pending = submit_pending(&mut d, &log, &id);
    let mut review = json!({
        "source": log["source"], "cell": CELL, "base_commit": root, "base_ir_hash": ir,
        "candidate_ir_hash": candidate, "added_caps": ["log"], "decision": "pending",
    });
    let pending_ledger = f.ledger(STORE);
    assert_eq!(operator(&mut d, "review", &id), review);
    assert_eq!(d.ok("proposal", target(&id)), pending);

    // Treat byte-different source as a different proposal even if it checks to the same IR.
    let mut other_text = log.clone();
    other_text["source"] = json!(format!("{}\n", log["source"].as_str().unwrap()));
    let mut other_cap = log.clone();
    other_cap["source"] = d.proposal(&mut f, CLOCK)["source"].clone();
    let mut other_nonce = log.clone();
    other_nonce["nonce"] = json!(f.nonce());
    let mut other_commit = log.clone();
    other_commit["base_commit"] = json!(root.as_u64().unwrap() + 1);
    let mut other_ir = log.clone();
    other_ir["base_ir_hash"] = json!("0".repeat(64));
    for (proposal, cell) in [
        (&other_text, CELL), (&other_cap, CELL), (&other_nonce, CELL),
        (&log, "other"), (&other_commit, CELL), (&other_ir, CELL),
    ] {
        let wrong_id = proposal_id(proposal, cell);
        assert_ne!(wrong_id, id);
        assert_unknown(&d.operator("approve", target(&wrong_id)));
    }
    for method in ["review", "approve", "deny"] {
        assert_eq!(error_code(&d.agent(method, target(&id))), "E_UNKNOWN_METHOD");
        assert_unknown(&d.operator(method, target(&"f".repeat(64))));
    }
    let wrong_cell = d.operator("approve", json!({"proposal_id": id, "cell": "other"}));
    assert_eq!(error_code(&wrong_cell), "E_BAD_REQUEST");
    assert_eq!(f.ledger(STORE), pending_ledger, "unauthorized requests wrote a decision");
    assert_eq!(commits(&f), root_commits);
    assert_live(&mut d, &root, &ir, json!([]), 41);
    d.stop();

    let mut d = start(&f, CELL, STORE, RUN, &[]);
    assert_eq!(d.ok("proposal", target(&id)), pending);
    assert_eq!(operator(&mut d, "review", &id), review);
    assert_eq!(commits(&f), root_commits);
    assert_live(&mut d, &root, &ir, json!([]), 41);
    let receipt = operator(&mut d, "approve", &id);
    assert_eq!(receipt["proposal_id"], id);
    assert_commit(&f, &receipt, &root, candidate, json!(["log"]));
    assert_live(&mut d, &receipt["commit_id"], candidate, json!(["log"]), 83);
    review["decision"] = json!("approved");
    assert_eq!(operator(&mut d, "review", &id), review);
    d.stop();

    let mut d = start(&f, CELL, STORE, RUN, &[]);
    assert_live(&mut d, &receipt["commit_id"], candidate, json!(["log"]), 83);
    let decided_ledger = f.ledger(STORE);
    let decided_commits = commits(&f);
    assert_eq!(d.ok("proposal", target(&id)), receipt);
    assert_eq!(d.ok("submit", log), receipt);
    assert_eq!(operator(&mut d, "deny", &id), receipt);
    assert_eq!(operator(&mut d, "approve", &id), receipt);
    assert_eq!(operator(&mut d, "review", &id), review);
    for variant in [other_text, other_cap, other_nonce, other_commit, other_ir] {
        assert_eq!(error_code(&d.agent("submit", variant)), "E_PATCH_STALE_BASE");
    }
    assert_eq!(f.ledger(STORE), decided_ledger);
    assert_eq!(commits(&f), decided_commits);

    // Even on the new base, only log is granted; a real clock candidate still needs approval.
    let clock = d.proposal(&mut f, CLOCK);
    let clock_id = proposal_id(&clock, CELL);
    submit_pending(&mut d, &clock, &clock_id);
    let clock_review = operator(&mut d, "review", &clock_id);
    assert_eq!(clock_review["added_caps"], json!(["clock"]));
    assert_live(&mut d, &receipt["commit_id"], candidate, json!(["log"]), 83);
    assert_eq!(commits(&f), decided_commits);
    let granted = operator(&mut d, "approve", &clock_id);
    assert_commit(&f, &granted, &receipt["commit_id"], &clock_review["candidate_ir_hash"], json!(["clock", "log"]));
    assert_live(&mut d, &granted["commit_id"], &clock_review["candidate_ir_hash"], json!(["clock", "log"]), 91);
    d.stop();
}

#[test]
fn same_ir_commit_stales_approval_and_releases_the_slot() {
    if !sandbox() { return; }
    let mut f = Fixture::new();
    let mut d = boot(&f);
    let (root, ir, _, _) = head(&mut d);
    let root_commits = commits(&f);
    let log = d.proposal(&mut f, LOG);
    let id = proposal_id(&log, CELL);
    let pending = submit_pending(&mut d, &log, &id);
    let before = f.ledger(STORE);

    let competing = d.proposal(&mut f, LOG);
    let competing_id = proposal_id(&competing, CELL);
    assert_eq!(error_code(&d.agent("submit", competing)), "E_CELL_BUSY");
    assert_unknown(&d.agent("proposal", target(&competing_id)));
    assert_eq!(d.ok("submit", log.clone()), pending);
    assert_eq!(f.ledger(STORE), before);
    assert_eq!(commits(&f), root_commits);
    assert_live(&mut d, &root, &ir, json!([]), 41);

    let repair = d.proposal(&mut f, REPAIR);
    let repaired = d.ok("submit", repair);
    assert_commit(&f, &repaired, &root, &ir, json!([]));
    let base = &repaired["commit_id"];
    assert_live(&mut d, base, &ir, json!([]), 52);
    let repair_commits = commits(&f);
    assert_eq!(d.ok("proposal", target(&id)), pending);
    let stale = operator(&mut d, "approve", &id);
    assert_eq!(stale["status"], "failed", "{stale}");
    assert_eq!(stale["error"]["code"], "E_PATCH_STALE_BASE", "{stale}");
    assert_eq!(d.ok("proposal", target(&id)), stale);
    assert_eq!(d.ok("submit", log), stale);
    assert_live(&mut d, base, &ir, json!([]), 52);
    assert_eq!(commits(&f), repair_commits);

    let fresh = d.proposal(&mut f, LOG);
    let fresh_id = proposal_id(&fresh, CELL);
    submit_pending(&mut d, &fresh, &fresh_id);
    let denied = operator(&mut d, "deny", &fresh_id);
    assert_eq!(denied["status"], "denied", "{denied}");
    assert_eq!(denied["error"]["code"], "E_CAP_NOT_GRANTED", "{denied}");
    assert_eq!(d.ok("proposal", target(&fresh_id)), denied);
    assert_eq!(operator(&mut d, "review", &fresh_id)["decision"], "denied");
    assert_eq!(operator(&mut d, "approve", &fresh_id), denied);
    assert_live(&mut d, base, &ir, json!([]), 52);
    assert_eq!(commits(&f), repair_commits);
    d.stop();
}

#[test]
fn conflicting_operator_decisions_record_one_outcome() {
    if !sandbox() { return; }
    let mut f = Fixture::new();
    let mut d = boot(&f);
    let (root, ir, _, _) = head(&mut d);
    let root_commits = commits(&f);
    let log = d.proposal(&mut f, LOG);
    let id = proposal_id(&log, CELL);
    submit_pending(&mut d, &log, &id);
    let review = operator(&mut d, "review", &id);
    let target = target(&id);
    let mut a = d.operator_stream();
    let mut b = d.operator_stream();
    let gate = Barrier::new(2);
    let (approved, denied) = thread::scope(|s| {
        let approve = s.spawn(|| {
            gate.wait();
            result(exchange(&mut a, "a", &frame("a", "approve", &target)))
        });
        let deny = s.spawn(|| {
            gate.wait();
            result(exchange(&mut b, "b", &frame("b", "deny", &target)))
        });
        (approve.join().unwrap(), deny.join().unwrap())
    });
    assert_eq!(approved, denied);
    assert_eq!(d.ok("proposal", target.clone()), approved);
    assert_eq!(approved["proposal_id"], id);
    let (decision, event) = match approved["status"].as_str() {
        Some("committed") => {
            let candidate = &review["candidate_ir_hash"];
            assert_commit(&f, &approved, &root, candidate, json!(["log"]));
            assert_live(&mut d, &approved["commit_id"], candidate, json!(["log"]), 83);
            ("approved", "operator_approve")
        }
        Some("denied") => {
            assert_eq!(approved["error"]["code"], "E_CAP_NOT_GRANTED");
            assert_live(&mut d, &root, &ir, json!([]), 41);
            assert_eq!(commits(&f), root_commits);
            ("denied", "operator_deny")
        }
        other => panic!("expected a terminal decision, got {other:?}: {approved}"),
    };
    assert_eq!(operator(&mut d, "review", &id)["decision"], decision);
    let decisions: Vec<_> = records(&f.ledger(STORE)).into_iter()
        .filter(|r| r[1]["id"] == id).map(|mut r| r[1]["op"].take()).collect();
    assert_eq!(decisions, [json!(event)]);
    d.stop();
}

#[test]
fn approved_probation_trap_restores_state_and_leaves_grants_unraised() {
    if !sandbox() { return; }
    let mut f = Fixture::new();
    let mut d = boot(&f);
    let (root, ir, _, _) = head(&mut d);
    let root_commits = commits(&f);
    let trap = LOG.replace("s.count = 83;", "s.count = 83;\n            assert s.count == 82;");
    let log = d.proposal(&mut f, &trap);
    let id = proposal_id(&log, CELL);
    submit_pending(&mut d, &log, &id);
    assert_live(&mut d, &root, &ir, json!([]), 41);
    let failed = operator(&mut d, "approve", &id);
    assert_eq!(failed["status"], "failed", "{failed}");
    assert_eq!(failed["error"]["code"], "E_PROBATION_TRAP", "{failed}");
    assert_eq!(failed["error"]["details"]["rolled_back"], true, "{failed}");
    assert_eq!(failed["error"]["details"]["fault"]["phase"], "probation", "{failed}");
    assert_eq!(operator(&mut d, "review", &id)["decision"], "approved");
    assert_live(&mut d, &root, &ir, json!([]), 41);
    assert_eq!(commits(&f), root_commits);
    d.stop();

    let mut d = start(&f, CELL, STORE, RUN, &[]);
    assert_eq!(d.ok("proposal", target(&id)), failed);
    assert_eq!(operator(&mut d, "approve", &id), failed);
    let retry = d.proposal(&mut f, LOG);
    let retry_id = proposal_id(&retry, CELL);
    submit_pending(&mut d, &retry, &retry_id);
    assert_live(&mut d, &root, &ir, json!([]), 41);
    assert_eq!(commits(&f), root_commits);
    d.stop();
}
