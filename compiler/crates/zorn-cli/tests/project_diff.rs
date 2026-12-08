//! Offline patch derivation from two checked full programs (DESIGN.md §10.1, `zorn diff`).
//!
//! `diff` runs without a C compiler, host or runtime directory and must not write anything.
//! Its patch bytes are replayed with `verify` and compared with the trusted
//! `apply --dry-run --emit-patch` against a scripted host that serves the same base program.
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{fs, thread};

use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_zorn");
const ORACLE: &str = include_str!("../../../../tests/projects/work_queue/expected.zorn");
const TYPES: &str = include_str!("../../../../examples/work-queue/types.zorn");
const OPS: &str = include_str!("../../../../examples/work-queue/queue/operations.zorn");
const CELL: &str = include_str!("../../../../examples/work-queue/cell.zorn");
const SEED_HASH: &str = "2e5dc5bfcd2a632ecd557808061b7ce5096e2482fc119b790ada565a691ce2c6";
/// The documented reference edit (examples/work-queue/README.md, expectations.json).
const EDITED_HASH: &str = "5fdeb01ef9444359a65df6acf3419cb49adba948c678349e2cdca1ded6500783";
const PUSH_OLD: &str = "/// queue is full; the refusal is counted in `rejected`.
fn queue_push(inout q: QueueState, job: i64) -> bool {
";
const PUSH_NEW: &str = "/// queue is full; the refusal is counted in `rejected`. Job ids are positive: 0 marks a free
/// slot, so a job id of 0 or below is refused without being counted.
fn queue_push(inout q: QueueState, job: i64) -> bool {
    if job <= 0 {
        return false;
    }
";

#[test]
fn diff_charges_both_project_operands_to_one_byte_quota() {
    let tmp = Tmp::new("quota");
    tmp.project("base/app.zornproj", &[("all.zorn", ORACLE)]);
    tmp.project("edit/app.zornproj", &[("all.zorn", &edit(ORACLE, PUSH_OLD, PUSH_NEW))]);
    let total_bytes = tmp.files().values().map(Vec::len).sum::<usize>();
    let details = |limit| json!({"path":"edit/all.zorn", "reason":"quota", "kind":"input_bytes",
        "limit":limit, "observed":limit + 1, "index":0});
    let before = tmp.files();
    let run = |limit: usize, exit| {
        let out = Command::new(BIN).current_dir(&tmp.0)
            .args(["--json", "diff", "base/app.zornproj", "edit/app.zornproj"])
            .env("ZORN_PROJECT_INPUT_BYTES", limit.to_string()).output().unwrap();
        assert_eq!(out.status.code(), Some(exit), "{out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    assert_eq!(run(total_bytes, 0)["result"]["ir_hash"], EDITED_HASH);
    let failure = run(total_bytes - 1, 3);
    assert_eq!(failure["error"]["code"], "E_INPUT_RESOURCE");
    assert_eq!(failure["error"]["details"], details(total_bytes - 1));
    assert_eq!(tmp.files(), before);
}

fn edit(text: &str, old: &str, new: &str) -> String {
    assert_eq!(text.matches(old).count(), 1, "{old}");
    text.replace(old, new)
}

// ---- Harness ------------------------------------------------------------------------------

struct Tmp(PathBuf);

static COUNTER: AtomicU64 = AtomicU64::new(0);

impl Tmp {
    fn new(tag: &str) -> Tmp {
        // The scripted host's socket path must stay below UNIX_PATH_MAX.
        let base = std::env::temp_dir();
        let base = if base.as_os_str().len() > 40 { PathBuf::from("/tmp") } else { base };
        let dir = base.join(format!("aldiff-{tag}-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Tmp(dir)
    }

    fn write(&self, name: &str, text: &str) {
        let file = self.0.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }

    fn project(&self, manifest: &str, members: &[(&str, &str)]) {
        let dir = Path::new(manifest).parent().unwrap();
        for (name, source) in members { self.write(dir.join(name).to_str().unwrap(), source); }
        let names: Vec<_> = members.iter().map(|(name, _)| name).collect();
        self.write(manifest, &json!({"format": "zorn.project/v1", "sources": names}).to_string());
    }

    /// Every file below the directory with its contents.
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

    fn run(&self, args: &[&str], json: bool, exit: i32) -> Output {
        let mut cmd = Command::new(BIN);
        if json { cmd.arg("--json"); }
        cmd.args(args).current_dir(&self.0).stdin(Stdio::null()).env("ZORN_RUNTIME_DIR", self.0.join("rt"));
        if args[0] == "diff" {
            // Offline: no compiler, no host, no runtime directory to discover.
            cmd.env("CC", "/no-such-compiler").env("ZORN_HOST", "/no-such-host")
                .env("ZORN_RUNTIME_DIR", self.0.join("no-such-runtime-dir"));
        }
        let before = (args[0] == "diff").then(|| self.files());
        let out = cmd.output().unwrap();
        assert_eq!(out.status.code(), Some(exit), "{args:?}: {out:?}");
        if let Some(before) = before { assert_eq!(self.files(), before, "diff wrote a file: {args:?}"); }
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

    /// `diff` in both output modes. On success the text stdout is exactly the JSON `result.text`;
    /// on failure it is empty and the JSON error is returned.
    fn diff(&self, args: &[&str], exit: i32) -> Value {
        let mut all = vec!["diff"];
        all.extend_from_slice(args);
        let v = self.json(&all, exit);
        let text = self.run(&all, false, exit).stdout;
        if exit == 0 {
            let result = &v["result"];
            assert_eq!(text, result["text"].as_str().unwrap().as_bytes());
            let keys: Vec<_> = result.as_object().unwrap().keys().map(String::as_str).collect();
            // Nothing that resembles authority: no grant, receipt, commit ID or nonce.
            assert_eq!(keys, ["added", "base_ir_hash", "cell_name", "changed", "ir_hash", "migration", "removed", "reordered", "text"]);
            result.clone()
        } else {
            assert!(text.is_empty(), "a rejected edit printed {}", String::from_utf8_lossy(&text));
            v["error"].clone()
        }
    }
}

impl Drop for Tmp {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

/// Serves `base` as the running `work_queue` with no granted capabilities. Any request that would
/// change the program fails the test.
fn scripted_host(t: &Tmp, base: &str) {
    let ir = String::from_utf8(t.run(&["ir", base], false, 0).stdout).unwrap();
    let hash = t.json(&["check", base], 0)["result"]["ir_hash"].as_str().unwrap().to_string();
    let rt = t.0.join("rt");
    fs::create_dir_all(&rt).unwrap();
    fs::set_permissions(&rt, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let pid = std::process::id();
    let socket = rt.join(format!("work_queue-{pid}.sock"));
    let listener = UnixListener::bind(&socket).unwrap();
    fs::write(rt.join(format!("work_queue-{pid}.json")),
        json!({"pid": pid, "cell_name": "work_queue", "socket": socket, "started_at": 0, "project_dir": t.0, "store_dir": null}).to_string()).unwrap();
    thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(conn) = conn else { return };
            let mut writer = conn.try_clone().unwrap();
            for line in BufReader::new(conn).lines() {
                let Ok(line) = line else { break };
                let req: Value = serde_json::from_str(&line).unwrap();
                let result = match req["method"].as_str().unwrap() {
                    "inspect" => json!({"generation": 1, "ir_hash": hash, "caps": {"granted": []}}),
                    "source" => json!({"format": "ir", "text": ir, "ir_hash": hash}),
                    method => panic!("unexpected RPC {method}"),
                };
                writeln!(writer, "{}", json!({"v": 1, "id": req["id"], "ok": true, "result": result})).unwrap();
            }
        }
    });
}

/// Replays the derived bytes against the served base with the same ceiling and compares them
/// with trusted `apply`.
fn agrees_with_apply(t: &Tmp, derived: &Value, edited: &str, grant: Option<&str>, migrate: Option<&str>) {
    let grant: Vec<_> = grant.into_iter().flat_map(|caps| ["--grant", caps]).collect();
    t.write("derived.zorn", derived["text"].as_str().unwrap());
    let replay = t.json(&[&["verify", "work_queue", "derived.zorn"][..], &grant].concat(), 0)["result"].clone();
    assert_eq!((&replay["base_ir_hash"], &replay["ir_hash"]), (&derived["base_ir_hash"], &derived["ir_hash"]));

    let base = derived["base_ir_hash"].as_str().unwrap();
    let mut apply = vec!["apply", "work_queue", edited, "--base", base, "--dry-run", "--emit-patch", "trusted.zorn"];
    apply.extend(&grant);
    apply.extend(migrate.into_iter().flat_map(|file| ["--migrate", file]));
    let trusted = t.json(&apply, 0)["result"].clone();
    assert_eq!(fs::read_to_string(t.0.join("trusted.zorn")).unwrap(), derived["text"].as_str().unwrap());
    for field in ["base_ir_hash", "ir_hash", "changed", "added", "removed", "migration", "reordered"] {
        assert_eq!(trusted[field], derived[field], "{field}");
    }
    fs::remove_file(t.0.join("trusted.zorn")).unwrap();
    fs::remove_file(t.0.join("derived.zorn")).unwrap();
}

fn seed_project(t: &Tmp, manifest: &str) {
    t.project(manifest, &[("types.zorn", TYPES), ("queue/operations.zorn", OPS), ("cell.zorn", CELL)]);
}

// ---- Tests --------------------------------------------------------------------------------

#[test]
fn single_and_project_operands_derive_the_same_reference_patch() {
    let t = Tmp::new("ref");
    t.write("seed.zorn", ORACLE);
    t.write("edited.zorn", &edit(ORACLE, PUSH_OLD, PUSH_NEW));
    seed_project(&t, "base/queue.zornproj");
    // A different partition of the edited declarations, in another directory.
    let ops = edit(OPS, PUSH_OLD, PUSH_NEW);
    t.project("work/edited.zornproj", &[("a/types.zorn", TYPES), ("app.zorn", &format!("{ops}\n{CELL}"))]);

    let mut derived = Vec::new();
    for (base, edited) in [("seed.zorn", "work/edited.zornproj"), ("base/queue.zornproj", "edited.zorn"),
        ("base/queue.zornproj", "work/edited.zornproj"), ("seed.zorn", "edited.zorn")]
    {
        let result = t.diff(&[base, edited], 0);
        assert_eq!((result["base_ir_hash"].as_str(), result["ir_hash"].as_str()), (Some(SEED_HASH), Some(EDITED_HASH)), "{base} {edited}");
        assert_eq!(result["changed"], json!(["queue_push"]));
        assert_eq!((&result["added"], &result["removed"], &result["migration"], &result["reordered"]),
            (&json!([]), &json!([]), &Value::Null, &json!(false)));
        // Member paths never enter the patch.
        for name in ["operations", "app.zorn", "work/", "base/"] { assert!(!result["text"].as_str().unwrap().contains(name), "{name}"); }
        derived.push(result);
    }
    assert!(derived.windows(2).all(|w| w[0] == w[1]), "operands of either kind derive one patch");
    assert_eq!(t.json(&["check", "work/edited.zornproj"], 0)["result"]["ir_hash"], EDITED_HASH);

    scripted_host(&t, "seed.zorn");
    agrees_with_apply(&t, &derived[0], "work/edited.zornproj", None, None);
    agrees_with_apply(&t, &derived[0], "edited.zorn", None, None);
}

#[test]
fn unchanged_repartitioned_and_footer_edits_emit_no_patch() {
    let t = Tmp::new("noop");
    seed_project(&t, "base/queue.zornproj");
    t.project("moved/other.zornproj", &[("all/types.zorn", TYPES), ("rest.zorn", &format!("{OPS}\n{CELL}"))]);
    t.project("reordered/queue.zornproj", &[("cell.zorn", CELL), ("types.zorn", TYPES), ("operations.zorn", OPS)]);
    for edited in ["base/queue.zornproj", "moved/other.zornproj", "reordered/queue.zornproj"] {
        let error = t.diff(&["base/queue.zornproj", edited], 1);
        assert_eq!(error["code"], "E_PATCH_NOOP", "{edited}");
    }
    // A whole-program diagnostic anchors at the last member's EOF.
    let v = t.json(&["diff", "base/queue.zornproj", "moved/other.zornproj"], 1);
    assert_eq!(v["diagnostics"][0]["span"]["file"], "moved/rest.zorn");

    t.project("footer/queue.zornproj", &[("types.zorn", TYPES), ("queue/operations.zorn", OPS),
        ("cell.zorn", &format!("{CELL}// A new footer comment.\n"))]);
    let v = t.json(&["diff", "base/queue.zornproj", "footer/queue.zornproj"], 1);
    let d = &v["diagnostics"][0];
    assert_eq!((d["code"].as_str(), d["details"]["edit"].as_str(), d["span"]["file"].as_str()),
        (Some("E_APPLY_UNREPRESENTABLE"), Some("file_footer"), Some("footer/cell.zorn")));
    assert!(t.run(&["diff", "base/queue.zornproj", "footer/queue.zornproj"], false, 1).stdout.is_empty());
}

#[test]
fn rejected_operands_emit_no_patch_and_name_the_member() {
    let t = Tmp::new("reject");
    t.write("seed.zorn", ORACLE);
    let bad = edit(OPS, "        return false;\n    }\n    let tail", "        return 0;\n    }\n    let tail");
    t.project("bad/queue.zornproj", &[("types.zorn", TYPES), ("queue/operations.zorn", &bad), ("cell.zorn", CELL)]);
    let v = t.json(&["diff", "seed.zorn", "bad/queue.zornproj"], 1);
    assert!(v["diagnostics"].as_array().unwrap().iter().all(|d| d["span"]["file"] == "bad/queue/operations.zorn"), "{v}");
    assert!(t.run(&["diff", "seed.zorn", "bad/queue.zornproj"], false, 1).stdout.is_empty());
    // An invalid base is reported, not derived against.
    let v = t.json(&["diff", "bad/queue.zornproj", "seed.zorn"], 1);
    assert_eq!(v["diagnostics"][0]["span"]["file"], "bad/queue/operations.zorn");

    t.write("patch.zorn", &format!("patch work_queue base #{SEED_HASH} {{\n    fn queue_capacity() -> usize {{ return 4usize; }}\n}}\n"));
    for args in [["patch.zorn", "seed.zorn"], ["seed.zorn", "patch.zorn"]] {
        assert_eq!(t.json(&["diff", args[0], args[1]], 1)["diagnostics"][0]["code"], "E_FILE_KIND");
    }
    assert_eq!(t.json(&["diff", "seed.zorn", "missing.zornproj"], 3)["error"]["code"], "E_IO");
    assert_eq!(t.json(&["diff", "seed.zorn"], 2)["error"]["code"], "E_USAGE");
}

#[test]
fn additions_the_merge_appends_report_the_merged_order() {
    let t = Tmp::new("reorder");
    t.write("seed.zorn", ORACLE);
    let helper = "/// True when no job is queued.\nfn queue_empty(in q: QueueState) -> bool {\n    return q.len == 0usize;\n}\n\n";
    let ops = edit(OPS, "/// Removes", &format!("{helper}/// Removes"));
    t.project("edited/queue.zornproj", &[("cell.zorn", CELL), ("types.zorn", TYPES), ("queue/operations.zorn", &ops)]);
    let result = t.diff(&["seed.zorn", "edited/queue.zornproj"], 0);
    assert_eq!((&result["added"], &result["reordered"]), (&json!(["queue_empty"]), &json!(true)));
    assert_eq!(result["changed"], json!([]), "moving existing declarations does not edit them");
    // The candidate is the merged program, not the edited order.
    assert_ne!(t.json(&["check", "edited/queue.zornproj"], 0)["result"]["ir_hash"], result["ir_hash"]);
    scripted_host(&t, "seed.zorn");
    agrees_with_apply(&t, &result, "edited/queue.zornproj", None, None);
}

#[test]
fn a_declared_capability_is_a_hypothetical_ceiling_only() {
    let t = Tmp::new("caps");
    t.write("seed.zorn", ORACLE);
    let cell = edit(CELL, "    caps: [];\n", "    caps: [log];\n");
    let logged = edit(&cell, "fn work_queue.size(in s: QueueState) -> usize {\n",
        "fn work_queue.size(in s: QueueState) caps [log] -> usize {\n    zorn_log_str(in \"size\");\n");
    let ext = "extern \"C\" fn zorn_log_str(in text: str) caps [log] -> void;\n\n";
    t.project("edited/queue.zornproj", &[("ext.zorn", ext), ("types.zorn", TYPES), ("queue/operations.zorn", OPS), ("cell.zorn", &logged)]);
    let result = t.diff(&["seed.zorn", "edited/queue.zornproj"], 0);
    assert!(result["text"].as_str().unwrap().contains("caps: [log];"), "{result}");

    scripted_host(&t, "seed.zorn");
    // The served process has no grant: trusted verification refuses without one.
    t.write("derived.zorn", result["text"].as_str().unwrap());
    let v = t.json(&["verify", "work_queue", "derived.zorn"], 1);
    assert_eq!(v["diagnostics"][0]["code"], "E_PATCH_CAP_ESCALATION");
    let v = t.json(&["apply", "work_queue", "edited/queue.zornproj", "--base", SEED_HASH, "--dry-run"], 1);
    assert_eq!(v["diagnostics"][0]["code"], "E_PATCH_CAP_ESCALATION");
    fs::remove_file(t.0.join("derived.zorn")).unwrap();
    agrees_with_apply(&t, &result, "edited/queue.zornproj", Some("log"), None);
}

#[test]
fn explicit_migrations_follow_the_apply_rules() {
    let t = Tmp::new("migrate");
    t.write("seed.zorn", ORACLE);
    let types = edit(TYPES, "    rejected: u64,\n", "    rejected: u64,\n    /// Number of accepted jobs.\n    accepted: u64,\n");
    let cell = edit(CELL, "rejected: 0u64 }", "rejected: 0u64, accepted: 0u64 }");
    t.project("edited/queue.zornproj", &[("types.zorn", &types), ("queue/operations.zorn", OPS), ("cell.zorn", &cell)]);

    let v = t.json(&["diff", "seed.zorn", "edited/queue.zornproj"], 1);
    let d = v["diagnostics"].as_array().unwrap().iter().find(|d| d["code"] == "E_PATCH_MISSING_MIGRATE").expect("missing migrate");
    let human = t.run(&["diff", "seed.zorn", "edited/queue.zornproj"], false, 1);
    assert!(String::from_utf8_lossy(&human.stderr).contains("replace <migration.zorn>:1:1"));
    let scaffold = d["fixes"][0]["replacement"].as_str().unwrap();
    t.write("m.zorn", &edit(scaffold, "return QueueState {\n", "return QueueState {\n            accepted: 0u64,\n"));
    let result = t.diff(&["seed.zorn", "edited/queue.zornproj", "--migrate", "m.zorn"], 0);
    let seed_state = "8f1ea1840f3418510f0d5d7b36e1fef3eb25131159ae3589100af8dec2b061c9";
    assert_eq!(result["migration"]["from_state_hash"], seed_state, "{result}");
    assert_ne!(result["migration"]["to_state_hash"], seed_state);
    assert!(result["text"].as_str().unwrap().contains("migrate QueueState#"));
    assert_eq!(t.json(&["check", "edited/queue.zornproj"], 0)["result"]["ir_hash"], result["ir_hash"]);

    // A same-IR repair keeps the base hash but carries a migration.
    assert_eq!(t.json(&["ir", "seed.zorn"], 0)["result"]["state_type_hash"], seed_state);
    t.write("repair.zorn", &format!("patch work_queue base #{SEED_HASH} {{
    migrate QueueState#{seed_state} -> QueueState (old) {{
        return QueueState {{ items: old.items, head: old.head, len: old.len, rejected: 0u64 }};
    }}
}}
"));
    let repair = t.diff(&["seed.zorn", "seed.zorn", "--migrate", "repair.zorn"], 0);
    assert_eq!((repair["ir_hash"].as_str(), &repair["changed"]), (Some(SEED_HASH), &json!([])));
    assert_eq!((&repair["migration"]["from_state_hash"], &repair["migration"]["to_state_hash"]), (&json!(seed_state), &json!(seed_state)));

    for (name, text) in [("wrong-base.zorn", "patch work_queue base #deadbeef {}\n".to_string()),
        ("wrong-cell.zorn", format!("patch other base #{SEED_HASH} {{}}\n")),
        ("not-migrate.zorn", format!("patch work_queue base #{SEED_HASH} {{ remove invariants; }}\n"))]
    {
        t.write(name, &text);
        assert_eq!(t.diff(&["seed.zorn", "edited/queue.zornproj", "--migrate", name], 1)["code"], "E_APPLY_MIGRATE_FILE", "{name}");
    }

    scripted_host(&t, "seed.zorn");
    agrees_with_apply(&t, &result, "edited/queue.zornproj", None, Some("m.zorn"));
    agrees_with_apply(&t, &repair, "seed.zorn", None, Some("repair.zorn"));
}

#[test]
fn migration_hint_needs_only_the_leaf_conversion_for_optional_handles() {
    let t = Tmp::new("handle-migrate");
    let base = "struct Particle { mass: i64 }
        struct State { parts: Arena<Option<Particle>>, head: Option<Handle<Option<Particle>>> }
        cell c { state: State; }
        fn c.init() -> State { return State { parts: arena_new(), head: None }; }
        fn c.step(inout _s: State, _dt: f64) -> void {}";
    t.write("base.zorn", base);
    t.write("edited.zorn", &base.replace("Particle", "Grain").replace("mass", "weight"));

    let v = t.json(&["diff", "base.zorn", "edited.zorn"], 1);
    let diagnostic = v["diagnostics"].as_array().unwrap().iter()
        .find(|d| d["code"] == "E_MIGRATE_UNDERIVABLE").expect("missing leaf migration");
    let scaffold = diagnostic["fixes"][0]["replacement"].as_str().unwrap();
    t.write("m.zorn", &edit(scaffold, "return Grain {", "return Grain { weight: old.mass,"));
    let result = t.diff(&["base.zorn", "edited.zorn", "--migrate", "m.zorn"], 0);
    let plan = result["migration"]["plan"].as_array().unwrap();
    assert!(plan.iter().any(|step| step["kind"] == "handle"));
    assert_eq!(plan.last().unwrap()["kind"], "derived-struct");
}

#[test]
fn apply_does_not_overwrite_its_input_files() {
    let t = Tmp::new("emit");
    t.write("seed.zorn", ORACLE);
    t.write("edited.zorn", &edit(ORACLE, PUSH_OLD, PUSH_NEW));
    t.project("edited/queue.zornproj", &[("types.zorn", TYPES), ("queue/operations.zorn", &edit(OPS, PUSH_OLD, PUSH_NEW)), ("cell.zorn", CELL)]);
    t.write("migration.zorn", &format!("patch work_queue base #{SEED_HASH} {{}}\n"));
    std::os::unix::fs::symlink("edited", t.0.join("alias")).unwrap();
    scripted_host(&t, "seed.zorn");

    for (edited, output, input) in [
        ("edited.zorn", "edited.zorn", "edited.zorn"),
        ("edited/queue.zornproj", "edited/queue.zornproj", "edited/queue.zornproj"),
        ("edited/queue.zornproj", "alias/queue/operations.zorn", "edited/queue/operations.zorn"),
        ("edited/queue.zornproj", "migration.zorn", "migration.zorn"),
    ] {
        let before = fs::read(t.0.join(input)).unwrap();
        let v = t.json(&["apply", "work_queue", edited, "--base", SEED_HASH, "--dry-run",
            "--migrate", "migration.zorn", "--emit-patch", output], 3);
        assert_eq!(v["error"]["code"], "E_IO");
        assert_eq!(v["error"]["details"]["path"], output);
        assert_eq!(v["error"]["details"]["input"], input);
        assert_eq!(fs::read(t.0.join(input)).unwrap(), before);
    }

    t.write("review.zorn", "// previous independent output\n");
    let expected = t.diff(&["seed.zorn", "edited/queue.zornproj"], 0);
    t.json(&["apply", "work_queue", "edited/queue.zornproj", "--base", SEED_HASH,
        "--dry-run", "--migrate", "migration.zorn", "--emit-patch", "review.zorn"], 0);
    assert_eq!(fs::read_to_string(t.0.join("review.zorn")).unwrap(), expected["text"].as_str().unwrap());
}

#[test]
fn payload_enum_migration_scaffolds_removed_and_widened_variants() {
    let t = Tmp::new("payload-enum-migrate");
    let base = "enum Job { Waiting, Running(u64), Failed(u32) }
        struct State { job: Job }
        cell work_queue { state: State; }
        fn work_queue.init() -> State { return State { job: Job::Running(1u64) }; }
        fn work_queue.step(inout _s: State, _dt: f64) -> void {}";
    let removed = "enum Job { Waiting, Failed(u32) }
        struct State { job: Job }
        cell work_queue { state: State; }
        fn work_queue.init() -> State { return State { job: Job::Waiting }; }
        fn work_queue.step(inout _s: State, _dt: f64) -> void {}";
    let gained = "enum Job { Waiting(u32), Running(u64), Failed(u32) }
        struct State { job: Job }
        cell work_queue { state: State; }
        fn work_queue.init() -> State { return State { job: Job::Waiting(0u32) }; }
        fn work_queue.step(inout _s: State, _dt: f64) -> void {}";
    t.write("base.zorn", base);
    t.write("removed.zorn", removed);
    t.write("gained.zorn", gained);
    let base_hash = t.json(&["check", "base.zorn"], 0)["result"]["ir_hash"].as_str().unwrap().to_string();
    scripted_host(&t, "base.zorn");

    for (edited_file, placeholder, fill, mig_file) in [
        ("removed.zorn", "// Variant Running(u64) was removed; return a Job value.", "return Job::Waiting;", "m_removed.zorn"),
        ("gained.zorn", "// Variant Waiting now carries a u32 payload; return a Job value.", "return Job::Waiting(0u32);", "m_gained.zorn"),
    ] {
        let diff_err = t.json(&["diff", "base.zorn", edited_file], 1);
        let diff_diag = diff_err["diagnostics"].as_array().unwrap().iter()
            .find(|d| d["code"] == "E_MIGRATE_UNDERIVABLE").expect("missing payload enum migration diagnostic");
        let scaffold = diff_diag["fixes"][0]["replacement"].as_str().unwrap();
        assert!(scaffold.contains("migrate Job#") && scaffold.contains("match old {"), "{scaffold}");
        assert!(scaffold.contains("::Waiting =>") && scaffold.contains("::Running(x) =>") && scaffold.contains("::Failed(x) =>"), "{scaffold}");

        let apply_err = t.json(&["apply", "work_queue", edited_file, "--base", &base_hash, "--dry-run"], 1);
        let apply_diag = apply_err["diagnostics"].as_array().unwrap().iter()
            .find(|d| d["code"] == "E_MIGRATE_UNDERIVABLE").expect("missing apply migration diagnostic");
        assert_eq!(apply_diag["fixes"][0]["replacement"].as_str(), Some(scaffold));

        t.write(mig_file, &edit(scaffold, placeholder, fill));
        let result = t.diff(&["base.zorn", edited_file, "--migrate", mig_file], 0);
        let plan = result["migration"]["plan"].as_array().unwrap();
        assert!(plan.iter().any(|step| step["from_type"] == "Job" && step["kind"] == "user"), "{plan:?}");
        assert_eq!(plan.last().unwrap()["kind"], "derived-struct", "{plan:?}");
        agrees_with_apply(&t, &result, edited_file, None, Some(mig_file));
    }
}
