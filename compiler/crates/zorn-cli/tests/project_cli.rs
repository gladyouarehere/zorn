//! End-to-end tests for local project inputs (DESIGN.md §10.1).
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use zorn_cli::pipeline::Scratch;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const BIN: &str = env!("CARGO_BIN_EXE_zorn");
const ORACLE: &str = include_str!("../../../../tests/projects/work_queue/expected.zorn");
const TYPES: &str = include_str!("../../../../examples/work-queue/types.zorn");
const OPS: &str = include_str!("../../../../examples/work-queue/queue/operations.zorn");
const CELL: &str = include_str!("../../../../examples/work-queue/cell.zorn");

#[test]
fn large_checkout_uses_the_same_ir_and_applies_against_the_exact_live_base() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/projects/large-input-contract/checkout.py");
    let out = Command::new("python3").arg("-B").arg(fixture).arg(BIN).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    print!("{}", String::from_utf8_lossy(&out.stdout));
}

fn run(cwd: &Path, args: &[&str], json: bool, exit: i32) -> Output {
    let mut cmd = Command::new(BIN);
    if json { cmd.arg("--json"); }
    if args[0] == "pack" { cmd.env("CC", "/no-such-compiler").env("ZORN_HOST", "/no-such-host"); }
    let out = cmd.args(args).current_dir(cwd).env("ZORN_RUNTIME_DIR", cwd.join("rt")).output().unwrap();
    assert_eq!(out.status.code(), Some(exit), "{args:?}: {out:?}");
    out
}

fn envelope(cwd: &Path, args: &[&str], exit: i32) -> Value {
    let out = run(cwd, args, true, exit);
    let text = std::str::from_utf8(&out.stdout).unwrap();
    assert_eq!(text.lines().count(), 1, "{args:?}: {text}");
    let v: Value = serde_json::from_str(text).unwrap();
    assert_eq!(v["command"], args[0]);
    assert_eq!(v["ok"], exit == 0, "{v}");
    assert!(v["diagnostics"].is_array());
    v
}

fn project(root: &Path, manifest: &str, members: &[(&str, &str)]) {
    for (name, source) in members {
        let file = root.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, source).unwrap();
    }
    let names: Vec<_> = members.iter().map(|(name, _)| name).collect();
    fs::write(root.join(manifest), json!({"format":"zorn.project/v1", "sources": names}).to_string()).unwrap();
}

#[test]
fn native_project_requires_explicit_trust_and_runs_the_math_example() {
    let tmp = Scratch::new("native-math").unwrap();
    let cwd = &tmp.0;
    for (name, contents) in [
        ("math.c", include_str!("../../../../examples/native-math/math.c")),
        ("main.zorn", include_str!("../../../../examples/native-math/main.zorn")),
        ("math.zornproj", include_str!("../../../../examples/native-math/math.zornproj")),
    ] { fs::write(cwd.join(name), contents).unwrap(); }
    envelope(cwd, &["check", "math.zornproj"], 0);
    for command in ["build", "run"] {
        let denied = envelope(cwd, &[command, "math.zornproj"], 2);
        assert_eq!(denied["error"]["details"]["reason"], "native_approval_required");
    }
    assert_eq!(run(cwd, &["run", "math.zornproj", "--allow-native"], false, 0).stdout, b"42\n");
    envelope(cwd, &["build", "math.zornproj", "--allow-native"], 0);
    let denied = envelope(cwd, &["run", "math.zornbundle"], 2);
    assert_eq!(denied["error"]["details"]["reason"], "native_approval_required");
    assert_eq!(run(cwd, &["run", "math.zornbundle", "--allow-native"], false, 0).stdout, b"42\n");

    // Unknown C symbols must still fail closed without a native project.
    let denied = envelope(cwd, &["check", "main.zorn"], 1);
    assert!(denied["diagnostics"].as_array().unwrap().iter().any(|d| d["code"] == "E_EXTERN_UNKNOWN"));
    // A failed relink must not replace the previously working bundle.
    fs::write(cwd.join("math.c"), "int other(void) { return 1; }\n").unwrap();
    assert_eq!(envelope(cwd, &["build", "math.zornproj", "--allow-native"], 1)["error"]["code"], "E_CC_FAILED");
    assert_eq!(run(cwd, &["run", "math.zornbundle", "--allow-native"], false, 0).stdout, b"42\n");
}

#[test]
fn native_library_and_opaque_output_arguments_cross_the_abi() {
    let tmp = Scratch::new("native-abi").unwrap();
    let cwd = &tmp.0;
    fs::write(cwd.join("app.zornproj"), r#"{"format":"zorn.project/v3","sources":["app.zorn"],"native":{"sources":["object.c"],"libraries":["m"]}}"#).unwrap();
    fs::write(cwd.join("object.c"), r#"
        #include <stddef.h>
        #include <stdint.h>
        struct Object { int32_t value; };
        static struct Object item = { 42 };
        struct Object *object(void) { return &item; }
        int32_t value(struct Object *p) { return p->value; }
        void release(struct Object **p) { *p = 0; }
        size_t text_bytes(const char *s, size_t n) { return n && s[0] == 'h' ? n : 0; }
        void paint(uint8_t *p, size_t n) { if (n) p[n-1] = 77; }
        int32_t last(const uint8_t *p, size_t n) { return n ? p[n-1] : -1; }
    "#).unwrap();
    fs::write(cwd.join("app.zorn"), r#"
        struct Object { unused: u8 }
        extern "C" fn object() caps [native] -> Handle<Object>;
        extern "C" fn value(p: Handle<Object>) caps [native] -> i32;
        extern "C" fn release(inout p: Handle<Object>) caps [native] -> void;
        extern "C" fn modf(n: f64, inout whole: f64) caps [native] -> f64;
        extern "C" fn text_bytes(in s: str) caps [native] -> usize;
        extern "C" fn paint(inout b: Bytes) caps [native] -> void;
        extern "C" fn last(in b: Bytes) caps [native] -> i32;
        assert text_bytes(in "hello") == 5;
        let mut b = bytes_new();
        assert last(in b) == -1;
        bytes_push(inout b, 0);
        paint(inout b);
        assert last(in b) == 77;
        let mut whole: f64 = 0.0;
        let fraction = modf(2.75, inout whole);
        assert fraction == 0.75;
        assert whole == 2.0;
        let mut p = object();
        assert value(p) == 42;
        release(inout p);
        println("ok");
    "#).unwrap();
    assert_eq!(run(cwd, &["run", "app.zornproj", "--allow-native"], false, 0).stdout, b"ok\n");
}

#[test]
fn relocation_and_repartition_preserve_the_single_file_artifacts() {
    let tmp = Scratch::new("pack").unwrap();
    let root = &tmp.0;
    fs::write(root.join("oracle.zorn"), ORACLE).unwrap();
    let raw_ir = run(root, &["ir", "oracle.zorn"], false, 0).stdout;
    let oracle_ir = envelope(root, &["ir", "oracle.zorn"], 0);
    let oracle_build = envelope(root, &["build", "oracle.zorn"], 0);
    let hash = format!("{:x}", Sha256::digest(&raw_ir));
    project(&root.join("src"), "queue.zornproj", &[("types.zorn", TYPES), ("queue/operations.zorn", OPS), ("cell.zorn", CELL)]);
    let moved = root.join("relocated");
    project(&moved, "renamed.zornproj", &[("new/header.zorn", TYPES), ("app.zorn", &format!("{OPS}\n{CELL}"))]);

    for (cwd, input) in [(root, "src/queue.zornproj"), (&moved, "renamed.zornproj")] {
        let pack = envelope(cwd, &["pack", input], 0);
        assert_eq!(pack["result"], json!({"text": ORACLE, "ir_hash": hash}));
        assert_eq!(run(cwd, &["pack", input], false, 0).stdout, ORACLE.as_bytes());
        assert_eq!(envelope(cwd, &["check", input], 0)["result"]["ir_hash"], hash);
        assert_eq!(run(cwd, &["ir", input], false, 0).stdout, raw_ir);
        let ir = envelope(cwd, &["ir", input], 0);
        for field in ["ir_hash", "ir", "state_type_hash", "type_hashes", "fn_body_hashes", "manifest"] {
            assert_eq!(ir["result"][field], oracle_ir["result"][field], "{input}: {field}");
        }
        let build = envelope(cwd, &["build", input], 0);
        assert_eq!(build["result"]["bundle_hash"], oracle_build["result"]["bundle_hash"]);
        let bundle = Path::new(input).with_extension("zornbundle");
        assert_eq!(build["result"]["dir"], json!(bundle));
        for name in ["source.zorn", "ir.json", "manifest.json", "generated.c"] {
            assert_eq!(fs::read(cwd.join(&bundle).join(name)).unwrap(), fs::read(root.join("oracle.zornbundle").join(name)).unwrap(), "{input}: {name}");
        }
    }
    assert_eq!(envelope(root, &["pack", "oracle.zorn"], 2)["error"]["code"], "E_USAGE");
}

#[test]
fn diagnostics_name_the_failed_member_or_the_last_eof() {
    let tmp = Scratch::new("diag").unwrap();
    let root = &tmp.0;
    let src = root.join("src");
    let eof = "// café 🙂";
    project(&src, "p.zornproj", &[("a.zorn", "struct S { x: u8 }"), ("z.zorn", eof)]);
    let check = || envelope(root, &["check", "src/p.zornproj"], 1);
    let none = check();
    assert_eq!(none["error"]["code"], "E_CELL_COUNT");
    let col = eof.chars().count() + 1;
    assert_eq!(none["diagnostics"][0]["span"], json!({"file":"src/z.zorn", "start":eof.len(), "end":eof.len(),
        "line":1, "end_line":1, "col":col, "end_col":col}));
    fs::write(src.join("z.zorn"), "struct S { y: i64 }").unwrap();
    let dup = check();
    assert_eq!(dup["error"]["code"], "E_DUPLICATE_DEF");
    assert_eq!(dup["diagnostics"][0]["span"]["file"], "src/z.zorn");
    fs::write(src.join("a.zorn"), "struct S { x: u8 } cell one { state: S; }").unwrap();
    fs::write(src.join("z.zorn"), "\ncell two { state: S; }").unwrap();
    let two = check();
    assert_eq!(two["error"]["code"], "E_CELL_COUNT");
    assert_eq!(two["diagnostics"][0]["details"]["found"], 2);
    assert_eq!(two["diagnostics"][0]["span"]["file"], "src/z.zorn");
    fs::write(src.join("z.zorn"), [eof.as_bytes(), b"\xff"].concat()).unwrap();
    let invalid = check();
    assert_eq!(invalid["error"]["code"], "E_LEX_INVALID_UTF8");
    assert_eq!(invalid["diagnostics"][0]["span"]["file"], "src/z.zorn");
    assert_eq!(invalid["diagnostics"][0]["span"]["start"], eof.len());
    fs::write(src.join("z.zorn"), "patch one base #12345678 {}").unwrap();
    assert_eq!(check()["error"]["code"], "E_FILE_KIND");
    assert_eq!(envelope(root, &["check", "src/z.zorn"], 0)["result"]["kind"], "patch");
}

#[test]
fn checker_errors_follow_manifest_order_and_the_fix_edits_the_authored_bytes() {
    let tmp = Scratch::new("fix").unwrap();
    let root = &tmp.0;
    let head = "extern \"C\" fn zorn_log_str(in msg: str) caps [log] -> void;\nstruct S { x: u8 }\ncell c { state: S; caps: [log]; }\nfn c.init() -> S { return S { x: 0 }; }\nfn set(inout s: S) -> void { s.x = 1; }\n";
    let step = "fn c.step(inout s: S, _dt: f64) caps [log] -> void {\n    zorn_log_str(in \"café 🙂\"); set(s);\n}\n";
    project(root, "p.zornproj", &[("z.zorn", &format!("{head}fn wrong() -> bool {{ return 1u8; }}")), ("a/step.zorn", step)]);
    let failed = envelope(root, &["pack", "p.zornproj"], 1);
    let ds: Vec<_> = failed["diagnostics"].as_array().unwrap().iter().filter(|d| d["severity"] == "error").collect();
    assert_eq!(ds.iter().map(|d| d["code"].as_str().unwrap()).collect::<Vec<_>>(), ["E_TYPE_MISMATCH", "E_ARG_MODE_MISMATCH"]);
    assert_eq!(failed["error"]["code"], ds[0]["code"]);
    assert_eq!(ds[0]["span"]["file"], "z.zorn");
    let out = run(root, &["pack", "p.zornproj"], false, 1);
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8(out.stderr).unwrap().contains("zorn_log_str(in \"café 🙂\"); set(s);"));
    let fix = &ds[1]["fixes"][0];
    let span = &fix["span"];
    let offset = step.rfind("s);").unwrap();
    let col = step[..offset].lines().last().unwrap().chars().count() + 1;
    assert_eq!(span, &json!({"file":"a/step.zorn", "start":offset, "end":offset, "line":2, "col":col, "end_line":2, "end_col":col}));
    let mut repaired = step.to_string();
    repaired.replace_range(span["start"].as_u64().unwrap() as usize..span["end"].as_u64().unwrap() as usize, fix["replacement"].as_str().unwrap());
    fs::write(root.join(span["file"].as_str().unwrap()), repaired).unwrap();
    fs::write(root.join("z.zorn"), head).unwrap();
    envelope(root, &["pack", "p.zornproj"], 0);
}

const STATE: &str = "struct S { n: i64 }";
const COUNTER: &str = "cell c { state: S; } fn c.init() -> S { return S { n: 0 }; } fn c.step(inout s: S, _dt: f64) -> void { s.n += 1; }";

#[test]
fn build_refuses_to_replace_a_project_member_through_an_output_directory_alias() {
    let tmp = Scratch::new("build-project-input").unwrap();
    let root = &tmp.0;
    let src = root.join("src");
    let comment = "// Comments in this authored file belong before the cell.\n";
    project(&src, "p.zornproj", &[("types.zorn", STATE), ("source.zorn", comment), ("c.zorn", COUNTER)]);
    symlink("src", root.join("out")).unwrap();
    let err = envelope(root, &["build", "src/p.zornproj", "-o", "out"], 3);
    assert_eq!(err["error"]["code"], "E_IO");
    assert_eq!(err["error"]["details"], json!({"path":"out/source.zorn", "input":"src/source.zorn"}));
    assert_eq!(fs::read_to_string(src.join("source.zorn")).unwrap(), comment);
    assert!(!src.join("generated.c").exists());
}

#[test]
fn build_refuses_to_replace_a_standalone_input_but_can_rebuild_elsewhere() {
    let tmp = Scratch::new("build-single-input").unwrap();
    let root = &tmp.0;
    let src = root.join("src");
    fs::create_dir(&src).unwrap();
    let original = format!("{STATE} {COUNTER}");
    fs::write(src.join("source.zorn"), &original).unwrap();
    symlink("src/source.zorn", root.join("input.zorn")).unwrap();
    let err = envelope(root, &["build", "input.zorn", "-o", "src"], 3);
    assert_eq!(err["error"]["code"], "E_IO");
    assert_eq!(err["error"]["details"], json!({"path":"src/source.zorn", "input":"input.zorn"}));
    assert_eq!(fs::read_to_string(src.join("source.zorn")).unwrap(), original);

    fs::create_dir(root.join("bundle")).unwrap();
    fs::write(root.join("bundle/keep.txt"), "keep me").unwrap();
    let build = || envelope(root, &["build", "input.zorn", "-o", "bundle"], 0);
    let first = build();
    fs::write(src.join("source.zorn"), original.replace("+= 1", "+= 2")).unwrap();
    assert_ne!(first["result"]["bundle_hash"], build()["result"]["bundle_hash"]);
    assert_eq!(fs::read_to_string(root.join("bundle/keep.txt")).unwrap(), "keep me");
}

#[test]
fn run_reports_project_input_errors_before_looking_up_the_host() {
    let tmp = Scratch::new("run-project-input").unwrap();
    let root = &tmp.0;
    fs::write(root.join("bad.zornproj"), "{}").unwrap();
    project(root, "bad-source.zornproj", &[("bad.zorn", "patch c base #12345678 {}")]);
    // A project-shaped directory is not a bundle even if it has a bundle manifest.
    fs::create_dir(root.join("bundle.zornproj")).unwrap();
    fs::write(root.join("bundle.zornproj/manifest.json"), r#"{"binary":"cell.so"}"#).unwrap();
    for (name, exit, code) in [
        ("bad.zornproj", 2, "E_USAGE"), ("bad-source.zornproj", 1, "E_FILE_KIND"),
        ("absent.zornproj", 3, "E_IO"), ("bundle.zornproj", 3, "E_IO"),
    ] {
        let out = Command::new(BIN).args(["--json", "run", "--store", name]).current_dir(root)
            .env("ZORN_HOST", root.join("no-host")).output().unwrap();
        assert_eq!(out.status.code(), Some(exit), "{name}: {out:?}");
        let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(reply["error"]["code"], code, "{name}: {reply}");
        if exit == 1 {
            assert_eq!(reply["diagnostics"][0]["span"]["file"], "bad.zorn");
        } else {
            assert_eq!(reply["error"]["details"]["path"], name);
        }
    }
}

#[test]
fn fmt_and_managed_worker_never_expand_a_project() {
    let tmp = Scratch::new("local").unwrap();
    let root = &tmp.0;
    project(root, "p.zornproj", &[("types.zorn", STATE), ("c.zorn", COUNTER)]);
    let manifest = fs::read_to_string(root.join("p.zornproj")).unwrap();
    let fmt = envelope(root, &["fmt", "--write", "p.zornproj"], 1);
    assert_eq!(fmt["diagnostics"][0]["span"]["file"], "p.zornproj");
    for source in ["p.zornproj", &manifest] {
        let mut worker = Command::new(env!("CARGO_BIN_EXE_zorn-build-worker")).current_dir(root)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        serde_json::to_writer(worker.stdin.take().unwrap(), &json!({"kind":"seed", "source":source, "granted":[], "build":false})).unwrap();
        let out = worker.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(1));
        let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(reply["diagnostics"][0]["span"]["file"], "<seed>");
    }
    for (name, text) in [("p.zornproj", manifest.as_str()), ("types.zorn", STATE), ("c.zorn", COUNTER)] {
        assert_eq!(fs::read_to_string(root.join(name)).unwrap(), text);
    }
}

struct Host(String);
impl Drop for Host {
    fn drop(&mut self) { let _ = Command::new(BIN).args(["stop", &self.0]).output(); }
}

#[test]
fn run_and_apply_accept_projects_but_patch_and_migration_slots_do_not() {
    let tmp = Scratch::new("live").unwrap();
    let root = &tmp.0;
    for args in [["run", "missing.zornproj", "--store"], ["run", "--store", "missing.zornproj"]] {
        let err = envelope(root, &args, 3);
        assert_eq!(err["error"]["code"], "E_IO");
        assert_eq!(err["error"]["details"]["path"], "missing.zornproj");
    }
    fs::create_dir(root.join("dir.zornproj")).unwrap();
    let dir = envelope(root, &["run", "dir.zornproj"], 3);
    assert_eq!(dir["error"]["details"]["path"], "dir.zornproj"); // not dir.zornproj/manifest.json
    project(root, "p.zornproj", &[("s.zorn", STATE), ("c.zorn", COUNTER)]);
    let started = envelope(root, &["run", "--store", "data.zornproj", "p.zornproj", "--detach", "--paused"], 0);
    let host = Host(started["result"]["socket"].as_str().unwrap().to_owned());
    let target = host.0.as_str();
    let base = started["result"]["ir_hash"].as_str().unwrap();
    fs::write(root.join("c.zorn"), COUNTER.replace("+= 1", "+= 2")).unwrap();
    project(root, "patch.zornproj", &[("p.zorn", &format!("patch c base #{base} {{}}"))]);
    for cmd in ["verify", "patch"] {
        let invalid = envelope(root, &[cmd, target, "patch.zornproj"], 1);
        assert_eq!(invalid["diagnostics"][0]["span"]["file"], "patch.zornproj");
    }
    let migrate = envelope(root, &["apply", target, "p.zornproj", "--base", base, "--migrate", "patch.zornproj"], 1);
    assert_eq!(migrate["error"]["code"], "E_APPLY_MIGRATE_FILE");
    assert_eq!(migrate["diagnostics"][0]["span"]["file"], "patch.zornproj");
    let edited = envelope(root, &["pack", "p.zornproj"], 0);
    envelope(root, &["apply", target, "p.zornproj", "--base", base, "--probation-ticks", "0"], 0);
    let live = envelope(root, &["source", target], 0);
    assert_eq!(live["result"]["text"], edited["result"]["text"]);
    assert_eq!(live["result"]["ir_hash"], edited["result"]["ir_hash"]);
    let stale = envelope(root, &["apply", target, "p.zornproj", "--base", base], 1);
    assert_eq!(stale["error"]["code"], "E_PATCH_STALE_BASE");
    envelope(root, &["tick", target], 0);
    assert_eq!(envelope(root, &["state", target, "--path", "n"], 0)["result"]["value"], 2);
}
