//! `zorn prepare` (DESIGN.md §10.4): offline verify/submit params from a saved source reply.
//!
//! `prepare` runs without a C compiler, host, runtime directory or socket and writes nothing.
//! Its `source` is the ordinary patch `diff` derives from the same programs; its stdout is exactly
//! the params object that `zorn managed ... verify|submit` reads from stdin.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::fs;

use zorn_cli::managed_wire::{Endpoint, Request, SubmitParams, VerifyParams};
use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_zorn");
/// The frozen v0.4 four-slot FIFO and its project form (tests/projects/work_queue/extents).
const FOUR: &str = include_str!("../../../../tests/projects/work_queue/extents/four.zorn");
const TYPES: &str = include_str!("../../../../examples/work-queue/with-extents/types.zorn");
const OPS: &str = include_str!("../../../../examples/work-queue/with-extents/queue/operations.zorn");
const CELL: &str = include_str!("../../../../examples/work-queue/with-extents/cell.zorn");
const MIGRATE: &str = include_str!("../../../../examples/work-queue/with-extents/migrate_capacity.zorn");
const FOUR_HASH: &str = "8ec52e8f245c6176b9a9e84460301a86028fcf9c5d995d3242cfb0db8bed9987";
const EIGHT_HASH: &str = "b441c8a683db526fb9d192949c1aa37c6309b424c8796da0d1960dac5d494fe4";
const STATE_HASH: &str = "8f1ea1840f3418510f0d5d7b36e1fef3eb25131159ae3589100af8dec2b061c9";
const NONCE: &str = "00112233445566778899aabbccddeeff";
/// 2^53 + 1: a double would round it to 2^53.
const BIG: u64 = (1 << 53) + 1;

/// The author's edit: `queue_pop` restarts `head` at slot 0 once the queue is empty.
const POP_OLD: &str = "    q.len -= 1usize;\n";
const POP_NEW: &str = "    q.len -= 1usize;\n    if q.len == 0usize {\n        q.head = 0usize;\n    }\n";
const CAP_OLD: &str = "    items: [i64; 4],\n";
const CAP_NEW: &str = "    items: [i64; 8],\n";

fn edit(text: &str, old: &str, new: &str) -> String {
    assert_eq!(text.matches(old).count(), 1, "{old}");
    text.replace(old, new)
}

// ---- Harness ------------------------------------------------------------------------------

struct Tmp(PathBuf);

static COUNTER: AtomicU64 = AtomicU64::new(0);

impl Tmp {
    fn new(tag: &str) -> Tmp {
        let dir = std::env::temp_dir()
            .join(format!("alprepare-{tag}-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Tmp(dir)
    }

    fn write(&self, name: &str, bytes: impl AsRef<[u8]>) {
        let file = self.0.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, bytes).unwrap();
    }

    /// The with-extents project at `dir`, with members as given.
    fn project(&self, dir: &str, types: &str, ops: &str, cell: &str) -> String {
        self.write(&format!("{dir}/types.zorn"), types);
        self.write(&format!("{dir}/queue/operations.zorn"), ops);
        self.write(&format!("{dir}/cell.zorn"), cell);
        let manifest = format!("{dir}/queue.zornproj");
        self.write(&manifest, json!({"format": "zorn.project/v1", "sources": ["types.zorn", "queue/operations.zorn", "cell.zorn"]}).to_string());
        manifest
    }

    /// What `zorn managed ... source --json` prints on success.
    fn reply(&self, name: &str, text: &str, hash: &str, commit: u64) -> String {
        let line = json!({"ok": true, "command": "managed", "result": {"text": text, "ir_hash": hash, "commit_id": commit}, "diagnostics": []});
        self.write(name, format!("{line}\n"));
        name.to_owned()
    }

    fn files(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        fn walk(dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() { walk(&path, out) } else { out.insert(path.clone(), fs::read(&path).unwrap_or_default()); }
            }
        }
        let mut out = BTreeMap::new();
        walk(&self.0, &mut out);
        out
    }

    /// Runs the CLI offline: no compiler, host or runtime directory can be found, and for
    /// `prepare` only a successful streaming invocation may change its declared output.
    fn run(&self, args: &[&str], json: bool, exit: i32) -> Output {
        let mut cmd = Command::new(BIN);
        if json { cmd.arg("--json"); }
        cmd.args(args).current_dir(&self.0).stdin(Stdio::null())
            .env("CC", "/no-such-compiler").env("ZORN_HOST", "/no-such-host")
            .env("ZORN_RUNTIME_DIR", self.0.join("no-such-runtime-dir"));
        let mut before = self.files();
        let out = cmd.output().unwrap();
        assert_eq!(out.status.code(), Some(exit), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        if args[0] == "prepare" {
            let mut after = self.files();
            if exit == 0 && let Some(flag) = args.iter().position(|arg| *arg == "--patch-out") {
                let output = self.0.join(args[flag + 1]);
                assert!(after.remove(&output).is_some(), "missing patch output");
                before.remove(&output);
            }
            assert!(after == before, "prepare changed unexpected files: {args:?}");
        }
        out
    }

    fn json(&self, args: &[&str], exit: i32) -> Value {
        let out = self.run(args, true, exit);
        let text = std::str::from_utf8(&out.stdout).unwrap();
        assert_eq!(text.lines().count(), 1, "{args:?}: {text}");
        let v: Value = serde_json::from_str(text).unwrap();
        assert_eq!((v["command"].as_str(), v["ok"].as_bool()), (Some(args[0]), Some(exit == 0)), "{v}");
        if exit != 0 { assert!(v.get("result").is_none(), "{v}"); }
        v
    }

    /// `prepare` in both modes, twice in text mode. On success returns the exact text stdout,
    /// which `--json` wraps once; on failure stdout is empty and the JSON error is returned.
    fn prepare(&self, args: &[&str], exit: i32) -> Result<String, Value> {
        let mut all = vec!["prepare"];
        all.extend_from_slice(args);
        let text = self.run(&all, false, exit).stdout;
        assert_eq!(self.run(&all, false, exit).stdout, text, "identical inputs gave different output: {all:?}");
        let v = self.json(&all, exit);
        if exit != 0 {
            assert!(text.is_empty(), "a failure printed params: {}", String::from_utf8_lossy(&text));
            return Err(v["error"].clone());
        }
        let text = String::from_utf8(text).unwrap();
        assert!(text.ends_with('\n') && text.lines().count() == 1, "{text}");
        assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), v["result"], "--json wraps the text params once");
        assert_eq!(v["diagnostics"], json!([]));
        Ok(text)
    }

    fn diff(&self, args: &[&str]) -> String {
        let mut all = vec!["diff"];
        all.extend_from_slice(args);
        String::from_utf8(self.run(&all, false, 0).stdout).unwrap()
    }
}

impl Drop for Tmp {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

/// The seed program as a single file and as a project, and the author's edit as a project.
fn workspace(t: &Tmp) -> (String, String, String) {
    t.write("four.zorn", FOUR);
    let project = t.project("pristine", TYPES, OPS, CELL);
    let edited = t.project("edited", TYPES, &edit(OPS, POP_OLD, POP_NEW), CELL);
    (String::from("four.zorn"), project, edited)
}

/// The params as `zorn managed` decodes them from stdin, and the decimal commit is spelled
/// exactly in the text.
fn verify_params(text: &str, commit: u64) -> VerifyParams {
    assert!(text.contains(&format!("\"base_commit\":{commit}")), "{text}");
    Request::from_params(Endpoint::Agent, "1".into(), "verify", text).unwrap_or_else(|e| panic!("{}", e.error.message));
    serde_json::from_str(text).unwrap()
}

// ---- Success ------------------------------------------------------------------------------

#[test]
fn prepare_pipes_exact_verify_and_submit_params() {
    let t = Tmp::new("ok");
    let (single, project, edited) = workspace(&t);
    let patch = t.diff(&[&single, &edited]);
    assert!(patch.starts_with(&format!("patch work_queue base #{FOUR_HASH} {{")), "{patch}");
    // The commit is copied exactly, even where a double would round it; equal source at two
    // commits is legitimate offline.
    for commit in [0, 1, BIG, u64::MAX] {
        let reply = t.reply(&format!("reply-{commit}.json"), FOUR, FOUR_HASH, commit);
        for before in [&single, &project] {
            let text = t.prepare(&[&reply, before, &edited], 0).unwrap();
            let params = verify_params(&text, commit);
            assert_eq!(params, VerifyParams { base_commit: commit, base_ir_hash: FOUR_HASH.parse().unwrap(), source: patch.clone() });
            // With a nonce: the same fields plus exactly that nonce, for `managed submit`.
            let text = t.prepare(&[&reply, before, &edited, "--nonce", NONCE], 0).unwrap();
            assert!(text.contains(&format!("\"base_commit\":{commit}")), "{text}");
            Request::from_params(Endpoint::Agent, "1".into(), "submit", &text).unwrap_or_else(|e| panic!("{}", e.error.message));
            let submit: SubmitParams = serde_json::from_str(&text).unwrap();
            assert_eq!(submit, SubmitParams { base_commit: commit, base_ir_hash: FOUR_HASH.parse().unwrap(),
                source: patch.clone(), nonce: NONCE.parse().unwrap() });
            // Verify params are not accepted as submit params, nor the reverse.
            assert!(serde_json::from_str::<SubmitParams>(&t.prepare(&[&reply, before, &edited], 0).unwrap()).is_err());
            assert!(serde_json::from_str::<VerifyParams>(&text).is_err());
        }
    }
    // Options may precede operands; `--opt=value` is the same option.
    let reply = t.reply("reply.json", FOUR, FOUR_HASH, BIG);
    let a = t.prepare(&["--nonce", NONCE, &reply, &single, &edited], 0).unwrap();
    let b = t.prepare(&[&reply, &single, &edited, &format!("--nonce={NONCE}")], 0).unwrap();
    assert_eq!(a, b);
    // A single-file edit and a project edit of the same program give the same params.
    t.write("edited.zorn", edit(FOUR, POP_OLD, POP_NEW));
    assert_eq!(t.prepare(&[&reply, &project, "edited.zorn"], 0).unwrap(), t.prepare(&[&reply, &single, &edited], 0).unwrap());
}

#[test]
fn prepare_never_serializes_a_path() {
    let t = Tmp::new("paths");
    let marker = "ws-never_serialize";
    t.write(&format!("{marker}/four.zorn"), FOUR);
    let edited = t.project(&format!("{marker}/edited"), TYPES, &edit(OPS, POP_OLD, POP_NEW), CELL);
    let reply = t.reply(&format!("{marker}/reply.json"), FOUR, FOUR_HASH, 7);
    for extra in [&[][..], &["--nonce", NONCE][..]] {
        let mut args = vec![reply.as_str(), &format!("{marker}/four.zorn"), &edited].into_iter().map(String::from).collect::<Vec<_>>();
        args.extend(extra.iter().map(|s| s.to_string()));
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let text = t.prepare(&args, 0).unwrap();
        assert!(!text.contains(marker) && !text.contains(t.0.to_str().unwrap()), "{text}");
        let keys: Vec<String> = serde_json::from_str::<BTreeMap<String, Value>>(&text).unwrap().into_keys().collect();
        let mut expected = vec!["base_commit", "base_ir_hash", "source"];
        if !extra.is_empty() { expected.insert(2, "nonce"); }
        assert_eq!(keys, expected);
    }
}

#[test]
fn prepare_carries_a_migration_and_refuses_a_missing_one() {
    let t = Tmp::new("migrate");
    let (single, project, _) = workspace(&t);
    let eight = t.project("eight", &edit(TYPES, CAP_OLD, CAP_NEW), OPS, CELL);
    t.write("migrate_capacity.zorn", MIGRATE);
    assert_eq!(t.json(&["check", &eight], 0)["result"]["ir_hash"], EIGHT_HASH);
    let reply = t.reply("reply.json", FOUR, FOUR_HASH, u64::MAX);
    let patch = t.diff(&[&project, &eight, "--migrate", "migrate_capacity.zorn"]);
    assert!(patch.contains(&format!("migrate QueueState#{STATE_HASH} -> QueueState (old)")), "{patch}");
    for before in [&single, &project] {
        let text = t.prepare(&[&reply, before, &eight, "--migrate", "migrate_capacity.zorn"], 0).unwrap();
        assert_eq!(verify_params(&text, u64::MAX).source, patch);
        // A changed state type without its migration is refused, as by `diff`.
        let e = t.prepare(&[&reply, before, &eight], 1).unwrap_err();
        assert_eq!(e["code"], "E_MIGRATE_UNDERIVABLE", "{e}");
    }
    // A missing migration file is an I/O error, reported after the base check.
    let e = t.prepare(&[&reply, &single, &eight, "--migrate", "absent.zorn"], 3).unwrap_err();
    assert_eq!(e["code"], "E_IO", "{e}");
}

#[test]
fn prepare_keeps_the_noop_and_same_schema_repair_distinction() {
    let t = Tmp::new("noop");
    let (single, project, _) = workspace(&t);
    let reply = t.reply("reply.json", FOUR, FOUR_HASH, 3);
    // An unchanged program, in any form, is a no-op and yields no params.
    for edited in [&single, &project] {
        assert_eq!(t.prepare(&[&reply, &single, edited], 1).unwrap_err()["code"], "E_PATCH_NOOP");
    }
    // The same program with an explicit same-schema migration is a repair.
    t.write("repair.zorn", format!("patch work_queue base #{FOUR_HASH} {{\n    /// Clears the refusal counter.\n    migrate QueueState#{STATE_HASH} -> QueueState (old) {{\n        return QueueState {{ rejected: 0u64, ..old }};\n    }}\n}}\n"));
    let patch = t.diff(&[&single, &project, "--migrate", "repair.zorn"]);
    let text = t.prepare(&[&reply, &project, &single, "--migrate", "repair.zorn", "--nonce", NONCE], 0).unwrap();
    let submit: SubmitParams = serde_json::from_str(&text).unwrap();
    assert_eq!((submit.source, submit.base_commit), (patch, 3));
}

// ---- Refusals -----------------------------------------------------------------------------

#[test]
fn prepare_refuses_a_stale_or_disagreeing_base_before_reading_the_edit() {
    let t = Tmp::new("stale");
    let (single, _, edited) = workspace(&t);
    // The pristine workspace already contains the edit: its hash is not the saved one.
    let stale = t.project("stale", TYPES, &edit(OPS, POP_OLD, POP_NEW), CELL);
    let stale_hash = t.json(&["check", &stale], 0)["result"]["ir_hash"].as_str().unwrap().to_owned();
    let reply = t.reply("reply.json", FOUR, FOUR_HASH, BIG);
    for edited in [edited.as_str(), "does-not-exist.zorn"] {
        let e = t.prepare(&[&reply, &stale, edited], 1).unwrap_err();
        assert_eq!(e["code"], "E_PATCH_STALE_BASE", "{e}");
        assert_eq!((e["details"]["expected"].as_str(), e["details"]["actual"].as_str()), (Some(FOUR_HASH), Some(stale_hash.as_str())));
    }
    // A reply of another program is stale for this workspace in the same way.
    let packed = String::from_utf8(t.run(&["pack", &stale], false, 0).stdout).unwrap();
    let other = t.reply("other.json", &packed, &stale_hash, 1);
    let e = t.prepare(&[&other, &single, &edited], 1).unwrap_err();
    assert_eq!((e["code"].as_str(), e["details"]["expected"].as_str(), e["details"]["actual"].as_str()),
        (Some("E_PATCH_STALE_BASE"), Some(stale_hash.as_str()), Some(FOUR_HASH)));
    // At the saved hash the saved text must be the canonical source byte for byte.
    for (i, text) in [format!("{FOUR}\n"), FOUR.replace("\n", "\r\n"), FOUR.replacen("///", "// ", 1)].iter().enumerate() {
        let reply = t.reply(&format!("text-{i}.json"), text, FOUR_HASH, 1);
        let e = t.prepare(&[&reply, &single, "does-not-exist.zorn"], 2).unwrap_err();
        assert_eq!((e["code"].as_str(), e["details"]["reason"].as_str()), (Some("E_USAGE"), Some("source")), "{e}");
    }
}

#[test]
fn prepare_reports_every_member_diagnostic_of_the_edit() {
    let t = Tmp::new("diag");
    let (single, _, _) = workspace(&t);
    let bad = "    let wrong: i64 = true;\n";
    let ops = edit(OPS, POP_OLD, &format!("{POP_OLD}{bad}"));
    let cell = edit(CELL, "    return s.len;\n", &format!("{bad}    return s.len;\n"));
    let broken = t.project("broken", TYPES, &ops, &cell);
    let reply = t.reply("reply.json", FOUR, FOUR_HASH, 1);
    let v = t.json(&["prepare", &reply, &single, &broken], 1);
    assert_eq!(v["error"]["code"], "E_TYPE_MISMATCH", "{v}");
    let files: Vec<&str> = v["diagnostics"].as_array().unwrap().iter()
        .filter(|d| d["code"] == "E_TYPE_MISMATCH").map(|d| d["span"]["file"].as_str().unwrap()).collect();
    assert_eq!(files.len(), 2, "{v}");
    assert!(files[0].ends_with("broken/queue/operations.zorn") && files[1].ends_with("broken/cell.zorn"), "{files:?}");
    // Text mode: the diagnostics name the members on stderr, stdout stays empty.
    let out = t.run(&["prepare", &reply, &single, &broken], false, 1);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.stdout.is_empty() && stderr.contains("broken/queue/operations.zorn") && stderr.contains("broken/cell.zorn"), "{stderr}");
}

#[test]
fn prepare_reports_missing_and_invalid_local_inputs() {
    let t = Tmp::new("io");
    let (single, _, edited) = workspace(&t);
    let reply = t.reply("reply.json", FOUR, FOUR_HASH, 1);
    fs::create_dir(t.0.join("dir.json")).unwrap();
    for args in [["absent.json", &single, &edited], ["dir.json", &single, &edited], [&reply, "absent.zorn", &edited], [&reply, &single, "absent.zorn"]] {
        assert_eq!(t.prepare(&args, 3).unwrap_err()["code"], "E_IO", "{args:?}");
    }
    // Not a source reply: another command's envelope, a failure, extra fields, a rounded commit.
    let source = json!({"text": FOUR, "ir_hash": FOUR_HASH, "commit_id": 1});
    let bad = [
        json!({"ok": true, "command": "source", "result": source, "diagnostics": []}).to_string(),
        json!({"ok": false, "command": "managed", "error": {"code": "E_X", "message": "", "details": {}}, "diagnostics": []}).to_string(),
        json!({"ok": true, "command": "managed", "result": {"text": FOUR, "ir_hash": FOUR_HASH, "commit_id": 1, "nonce": NONCE}, "diagnostics": []}).to_string(),
        json!({"ok": true, "command": "managed", "result": source, "diagnostics": []}).to_string().replace("\"commit_id\":1", "\"commit_id\":9007199254740993.0"),
        format!("{}\n{{}}", json!({"ok": true, "command": "managed", "result": source, "diagnostics": []})),
    ];
    for (i, text) in bad.iter().enumerate() {
        t.write(&format!("bad-{i}.json"), text);
        let e = t.prepare(&[&format!("bad-{i}.json"), "absent.zorn", "absent.zorn"], 2).unwrap_err();
        assert_eq!((e["code"].as_str(), e["details"]["reason"].as_str()), (Some("E_USAGE"), Some("schema")), "{text}: {e}");
    }
}

#[test]
fn prepare_rejects_bad_or_repeated_options_before_reading_anything() {
    let t = Tmp::new("usage");
    let (single, _, edited) = workspace(&t);
    let reply = t.reply("reply.json", FOUR, FOUR_HASH, 1);
    let upper = NONCE.to_uppercase();
    let cases: Vec<Vec<&str>> = vec![
        vec![],
        vec![&reply, &single],
        vec![&reply, &single, &edited, &edited],
        vec![&reply, &single, &edited, "--nonce"],
        vec![&reply, &single, &edited, "--nonce="],
        vec![&reply, &single, &edited, "--nonce", &upper],
        vec![&reply, &single, &edited, "--nonce", &NONCE[1..]],
        vec![&reply, &single, &edited, "--nonce", "00112233445566778899aabbccddeeff0"],
        vec![&reply, &single, &edited, "--nonce", "0x112233445566778899aabbccddeeff"],
        vec![&reply, &single, &edited, "--nonce", NONCE, "--nonce", NONCE],
        vec![&reply, &single, &edited, "--migrate", "m.zorn", "--migrate=m.zorn"],
        vec![&reply, &single, &edited, "--migrate"],
        vec![&reply, &single, &edited, "--migrate="],
        vec![&reply, &single, &edited, "--migrate", ""],
        vec![&reply, &single, &edited, "--grant", "clock"],
        vec![&reply, &single, &edited, "--dry-run"],
        vec![&reply, &single, &edited, "--base", FOUR_HASH],
        vec![&reply, &single, &edited, "--emit-patch", "out.zorn"],
    ];
    for args in &cases {
        let e = t.prepare(args, 2).unwrap_err();
        assert_eq!(e["code"], "E_USAGE", "{args:?}: {e}");
        // Usage is decided before any input is opened: the same refusal with every input absent.
        let inputs = [reply.as_str(), single.as_str(), edited.as_str()];
        let absent: Vec<&str> = args.iter().map(|&a| if inputs.contains(&a) { "absent" } else { a }).collect();
        assert_eq!(t.prepare(&absent, 2).unwrap_err()["code"], "E_USAGE", "{absent:?}");
    }
    // The command is listed with its usage.
    let help = t.json(&["help"], 0);
    let listed = help["result"]["commands"].as_array().unwrap().iter().find(|c| c["name"] == "prepare").expect("listed");
    assert!(listed["usage"].as_str().unwrap().contains("[--nonce HEX]"), "{listed}");
}

#[test]
fn prepare_bounds_the_derived_patch_text() {
    let t = Tmp::new("bound");
    let (single, _, _) = workspace(&t);
    // A doc comment of ~1.1 MiB on the edited operation: `diff` still derives the patch, but it
    // cannot be sent as managed source, so `prepare` refuses it without printing params.
    let doc = format!("/// {}\n", "x".repeat(96)).repeat(11_000);
    t.write("big.zorn", edit(FOUR, "fn queue_pop(", &format!("{doc}fn queue_pop(")));
    let patch = t.diff(&[&single, "big.zorn"]);
    assert!(patch.len() > 1 << 20, "{}", patch.len());
    let reply = t.reply("reply.json", FOUR, FOUR_HASH, 1);
    let e = t.prepare(&[&reply, &single, "big.zorn"], 2).unwrap_err();
    assert_eq!((e["code"].as_str(), e["details"]["limit"].as_str(), e["details"]["bytes"].as_u64()),
        (Some("E_USAGE"), Some("patch_bytes"), Some(patch.len() as u64)), "{e}");
}

#[test]
fn streamed_prepare_publishes_only_the_exact_patch_and_metadata() {
    use zorn_cli::managed_transfer::Artifact;
    use std::os::unix::fs::PermissionsExt;

    let t = Tmp::new("streamed");
    let (single, before, _) = workspace(&t);
    t.write("pristine/types.zorn", format!("{TYPES}\n{}", " ".repeat(9 << 20)));
    // Escaping expands these bytes substantially in an inline JSON request.
    let doc = format!("/// {}\n", r#"Zähler 𐐷 "\\""#.repeat(10)).repeat(7_500);
    let edited = t.project("streamed-edit", TYPES, &edit(OPS, "fn queue_pop(", &format!("{doc}fn queue_pop(")), CELL);
    let expected = t.diff(&[&single, &edited]);
    assert!(expected.len() > 1 << 20);
    assert!(serde_json::to_string(&expected).unwrap().len() > expected.len() + (200 << 10));
    t.write("base.zorn", FOUR);
    t.write("source.json", json!({
        "ok": true, "command": "managed", "diagnostics": [],
        "result": {"format": "zorn.managed-source/v3", "commit_id": u64::MAX,
            "ir_hash": FOUR_HASH, "artifact": Artifact::of(FOUR.as_bytes())}
    }).to_string());
    let args = ["prepare", "source.json", &before, &edited, "--base-source", "base.zorn",
        "--patch-out", "patch.zorn", "--nonce", NONCE];
    let envelope = t.json(&args, 0);
    assert_eq!(envelope["result"], json!({
        "format": "zorn.managed-patch/v3", "base_commit": u64::MAX, "base_ir_hash": FOUR_HASH,
        "patch": Artifact::of(expected.as_bytes()), "nonce": NONCE
    }));
    let patch = t.0.join("patch.zorn");
    assert_eq!(fs::read(&patch).unwrap(), expected.as_bytes());
    assert_eq!(fs::metadata(&patch).unwrap().permissions().mode() & 0o777, 0o600);
    let text = t.run(&args, false, 0);
    assert_eq!(serde_json::from_slice::<Value>(&text.stdout).unwrap(), envelope["result"]);
    assert!(!String::from_utf8_lossy(&text.stdout).contains("patch.zorn"));
}

#[test]
fn streamed_prepare_validates_the_snapshot_before_the_edit_and_protects_inputs() {
    use zorn_cli::managed_transfer::Artifact;

    let t = Tmp::new("streamed-refuse");
    let (single, before, edited) = workspace(&t);
    let mut metadata = json!({
        "ok":true, "command":"managed", "diagnostics":[],
        "result":{"format":"zorn.managed-source/v3", "commit_id":u64::MAX, "ir_hash":FOUR_HASH,
            "artifact":Artifact::of(FOUR.as_bytes())}
    });
    let args = ["prepare", "source.json", &before, "missing.zorn", "--base-source", "base.zorn",
        "--patch-out", "patch.zorn"];
    for (bytes, reason) in [(FOUR[..FOUR.len() - 1].to_owned(), "length"),
        (FOUR.replace("work_queue", "work_Queue"), "digest")]
    {
        t.write("source.json", metadata.to_string());
        t.write("base.zorn", bytes);
        let result = t.json(&args, 2);
        assert_eq!(result["error"]["code"], "E_TRANSFER_INVALID");
        assert_eq!(result["error"]["details"]["reason"], reason);
        assert!(!t.0.join("patch.zorn").exists());
    }
    t.write("base.zorn", FOUR);
    let mut stale = args;
    stale[2] = &edited;
    let result = t.json(&stale, 1);
    assert_eq!(result["error"]["code"], "E_PATCH_STALE_BASE");
    assert_eq!(result["error"]["details"]["expected"], FOUR_HASH);

    for input in ["source.json", "base.zorn", &single, "edited/queue/operations.zorn", &edited] {
        let path = t.0.join(input);
        assert!(path.exists(), "missing fixture {input}");
        fs::hard_link(&path, t.0.join("patch.zorn")).unwrap();
        let original = fs::read(&path).unwrap();
        let alias = ["prepare", "source.json", &single, &edited, "--base-source", "base.zorn", "--patch-out", "patch.zorn"];
        assert_eq!(t.json(&alias, 3)["error"]["code"], "E_IO");
        assert_eq!(fs::read(&path).unwrap(), original);
        fs::remove_file(t.0.join("patch.zorn")).unwrap();
    }
    metadata["result"]["artifact"] = json!([FOUR.len(), Artifact::of(FOUR.as_bytes()).sha256]);
    t.write("source.json", metadata.to_string());
    assert_eq!(t.json(&args, 2)["error"]["code"], "E_USAGE");
}
