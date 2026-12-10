//! Integration tests of the `zorn` binary (ticket tk-be4cdb, DESIGN.md §8.3).
//!
//! Every invocation runs with `--json` (unless the test is about the text mode) and checks that
//! stdout is exactly one JSON object in the envelope and that the exit code is the specified one.
//!
//! Three kinds of process tests:
//! - **Production host** (`runtime/build/zorn-host`, or `$ZORN_HOST`): `run` against
//!   it. While no native-service profile is admitted (tk-53b022) the host refuses before loading a
//!   cell, and these tests check the CLI's handling of that refusal; the live suite below is then
//!   skipped with a note. Once a profile is admitted the live suite runs in full.
//! - **Live suite**: every process command against real bundles and a real host.
//! - **Scripted host**: an in-process NDJSON server with a sidecar, for the client-side mechanics
//!   that need a misbehaving peer (transport failures, stale sidecars, refusals).

#[path = "../src/runtime_codes.rs"]
#[allow(dead_code)]
mod runtime_codes;

#[path = "cli_modules/launcher.rs"]
mod launcher;
#[path = "cli_modules/live.rs"]
mod live;
#[path = "cli_modules/units.rs"]
mod units;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::net::UnixListener;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_zorn");

fn fixture(name: &str) -> PathBuf { Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name) }

// ---- Harness ------------------------------------------------------------------------------

/// A private directory holding the runtime directory and test files. On drop every host started
/// in it is stopped (killed if need be) and the directory is removed.
struct Tmp {
    dir: PathBuf,
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

impl Tmp {
    fn new(tag: &str) -> Tmp {
        // Socket paths must stay below UNIX_PATH_MAX (108 bytes).
        let base = std::env::temp_dir();
        let base = if base.as_os_str().len() > 40 { PathBuf::from("/tmp") } else { base };
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!("alcli-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("rt")).unwrap();
        std::fs::set_permissions(dir.join("rt"), std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        Tmp { dir }
    }

    fn rt(&self) -> PathBuf { self.dir.join("rt") }

    fn path(&self, name: &str) -> PathBuf { self.dir.join(name) }

    /// Writes a file into the test directory.
    fn write(&self, name: &str, text: &str) -> PathBuf {
        let p = self.path(name);
        std::fs::write(&p, text).unwrap();
        p
    }

    /// Runs `zorn` with this runtime directory and the given arguments.
    fn run(&self, args: &[&str]) -> Run { self.run_env(args, &[]) }

    fn run_env(&self, args: &[&str], env: &[(&str, &str)]) -> Run {
        let mut cmd = Command::new(BIN);
        cmd.args(args).env("ZORN_RUNTIME_DIR", self.rt()).current_dir(&self.dir).stdin(Stdio::null());
        for (k, v) in env { cmd.env(k, v); }
        let out = cmd.output().unwrap();
        Run { code: out.status.code(), stdout: String::from_utf8_lossy(&out.stdout).into(), stderr: String::from_utf8_lossy(&out.stderr).into() }
    }

    /// Runs with `--json` and checks the envelope and the exit code.
    fn json(&self, args: &[&str], exit: i32) -> Value { self.json_env(args, &[], exit) }

    fn json_env(&self, args: &[&str], env: &[(&str, &str)], exit: i32) -> Value {
        let mut all = vec!["--json"];
        all.extend_from_slice(args);
        let run = self.run_env(&all, env);
        let command = if args[0] == "--socket-dir" { args[2] } else { args[0] };
        let v = run.envelope(command);
        assert_eq!(run.code, Some(exit), "exit code of {args:?}: {}\nstderr: {}", run.stdout, run.stderr);
        v
    }

    /// The `.json` and `.sock` files left in the runtime directory.
    fn leftovers(&self) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(self.rt()) else { return Vec::new() };
        let mut v: Vec<String> = entries.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".json") || n.ends_with(".sock") || n.ends_with(".tmplog")).collect();
        v.sort();
        v
    }

    fn sidecar_pids(&self) -> Vec<i32> {
        let Ok(entries) = std::fs::read_dir(self.rt()) else { return Vec::new() };
        entries.filter_map(|e| e.ok()).filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let stem = name.strip_suffix(".json")?;
            stem.rsplit_once('-')?.1.parse().ok()
        }).collect()
    }

    /// Asserts that no host process, socket or sidecar is left.
    fn assert_clean(&self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !self.leftovers().is_empty() && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(20)); }
        assert_eq!(self.leftovers(), Vec::<String>::new(), "files left in the runtime directory");
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        for pid in self.sidecar_pids() {
            if pid == std::process::id() as i32 { continue; }
            // SAFETY: plain kill(2) on a pid recorded by a host this test started.
            unsafe { libc::kill(pid, libc::SIGKILL); }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl Run {
    /// stdout must be exactly one JSON object in the envelope of §8.3.
    fn envelope(&self, command: &str) -> Value {
        let lines: Vec<&str> = self.stdout.lines().collect();
        assert_eq!(lines.len(), 1, "stdout must be one JSON line, got: {:?}\nstderr: {}", self.stdout, self.stderr);
        let v: Value = serde_json::from_str(lines[0]).unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {}", self.stdout));
        let obj = v.as_object().expect("an object");
        assert_eq!(v["command"], json!(command), "{v}");
        assert!(v["ok"].is_boolean() && v["diagnostics"].is_array(), "{v}");
        if v["ok"] == json!(true) {
            assert!(obj.contains_key("result") && !obj.contains_key("error"), "{v}");
        } else {
            assert!(obj.contains_key("error") && !obj.contains_key("result"), "{v}");
            assert!(v["error"]["code"].is_string() && v["error"]["message"].is_string() && v["error"]["details"].is_object(), "{v}");
        }
        assert_eq!(obj.len(), 4, "envelope has exactly ok, command, result|error, diagnostics: {v}");
        v
    }
}

fn error_code(v: &Value) -> &str { v["error"]["code"].as_str().unwrap_or("") }

/// Substitutes `#{{ir_hash}}` and `#{{type_hash:Name}}` from a live `inspect` (tests/conformance/README.md).
fn template(text: &str, inspect: &Value) -> String {
    let mut text = text.replace("{{ir_hash}}", inspect["ir_hash"].as_str().unwrap());
    while let Some((_, rest)) = text.clone().split_once("{{type_hash:") {
        let (name, _) = rest.split_once("}}").unwrap();
        let hash = inspect["manifest"]["types"].as_object().unwrap().iter()
            .find(|(_, t)| t["name"] == json!(name)).map(|(h, _)| h.clone()).unwrap_or_else(|| panic!("no type {name}"));
        text = text.replace(&format!("{{{{type_hash:{name}}}}}"), &hash);
    }
    text
}

fn phase_lines(run: &Run) -> Vec<Value> {
    run.stderr.lines().filter_map(|line| line.strip_prefix("ZORN_PHASE "))
        .map(|line| serde_json::from_str(line).unwrap()).collect()
}

fn assert_phase(event: &Value, name: &str, ok: bool) {
    assert_eq!(event["phase"], name);
    assert_eq!(event["ok"], ok);
    assert!(event["start_ns"].as_u64().unwrap() <= event["end_ns"].as_u64().unwrap());
}

#[test]
fn build_phase_trace_reports_success_and_reached_failures() {
    let t = Tmp::new("phase-build");
    let source = fixture("counter.zorn");
    let src = source.to_str().unwrap();
    let disabled = t.run_env(&["build", src, "-o", "disabled"], &[("ZORN_PHASE_TRACE", "0")]);
    assert_eq!(disabled.code, Some(0), "{}", disabled.stderr);
    assert!(phase_lines(&disabled).is_empty());

    let success = t.run_env(&["build", src, "-o", "success"], &[("ZORN_PHASE_TRACE", "1")]);
    assert_eq!(success.code, Some(0), "{}", success.stderr);
    let events = phase_lines(&success);
    assert_eq!(events.len(), 2);
    assert_phase(&events[0], "c_generation", true);
    assert_phase(&events[1], "c_build", true);
    assert!(events[1]["start_ns"].as_u64() <= events[0]["start_ns"].as_u64());
    assert!(events[0]["end_ns"].as_u64() <= events[1]["end_ns"].as_u64());
    assert!(events.iter().all(|e| e["base_ir_hash"].is_null() && e["ir_hash"].is_null()));

    let early = t.run_env(&["build", src, "-o", "early"], &[("ZORN_PHASE_TRACE", "1"), ("CC", "/no-such-zorn-compiler")]);
    assert_ne!(early.code, Some(0));
    let events = phase_lines(&early);
    assert_eq!(events.len(), 1);
    assert_phase(&events[0], "c_build", false);

    t.write("not-a-directory", "file");
    let late = t.run_env(&["build", src, "-o", "not-a-directory"], &[("ZORN_PHASE_TRACE", "1")]);
    assert_ne!(late.code, Some(0));
    let events = phase_lines(&late);
    assert_eq!(events.len(), 2);
    assert_phase(&events[0], "c_generation", true);
    assert_phase(&events[1], "c_build", false);
}

#[test]
fn live_verification_phase_trace_reports_success_and_failure() {
    let t = Tmp::new("phase-verify");
    let Some(_) = start(&t, "counter.zorn", &["--paused"]) else { return skip_note() };
    let inspect = t.json(&["inspect", "counter"], 0)["result"].clone();
    for (fixture_name, ok) in [("patch_v2.zorn", true), ("patch_rejected.zorn", false)] {
        let patch = t.write(fixture_name, &template(&std::fs::read_to_string(fixture(fixture_name)).unwrap(), &inspect));
        let run = t.run_env(&["--json", "verify", "counter", patch.to_str().unwrap()], &[("ZORN_PHASE_TRACE", "1")]);
        assert_eq!(run.code, Some(if ok { 0 } else { 1 }), "{}", run.stderr);
        let events = phase_lines(&run);
        assert_eq!(events.len(), 1);
        assert_phase(&events[0], "verification", ok);
        assert_eq!(events[0]["base_ir_hash"], inspect["ir_hash"]);
        assert_eq!(events[0]["ir_hash"].is_string(), ok);
    }
}

#[test]
fn cli_failure_envelopes_report_io_usage_and_missing_targets() {
    let t = Tmp::new("failures");
    for (command, arg, exit, code) in [
        ("ir", "missing.zorn", 3, "E_IO"),
        ("list", "extra", 2, "E_USAGE"),
        ("pause", "absent", 3, "E_TARGET_NOT_FOUND"),
        ("interrupt", "absent", 3, "E_TARGET_NOT_FOUND"),
        ("history", "absent", 3, "E_TARGET_NOT_FOUND"),
    ] {
        assert_eq!(error_code(&t.json(&[command, arg], exit)), code, "{command}");
    }
}

// ---- Offline commands -----------------------------------------------------------------------

#[test]
fn check_reports_hashes_and_warnings() {
    let t = Tmp::new("check");
    let counter = fixture("counter.zorn");
    let v = t.json(&["check", counter.to_str().unwrap()], 0);
    assert_eq!(v["result"]["kind"], json!("program"));
    assert_eq!(v["result"]["cell_name"], json!("counter"));
    // The worked example of DESIGN.md §4.6.
    assert!(v["result"]["ir_hash"].as_str().unwrap().starts_with("9ab4e20b"), "{v}");
    assert!(v["result"]["state_type_hash"].as_str().unwrap().starts_with("ab46a898"), "{v}");
    assert!(v["diagnostics"].as_array().unwrap().iter().any(|d| d["code"] == json!("W_UNUSED_PARAM")));
}

#[test]
fn check_parses_a_standalone_patch_without_claiming_live_verification() {
    let t = Tmp::new("checkpatch");
    // Both the base and the reference to an inherited function need the running program.
    t.write("edit.zorn", "patch counter base #deadbeef {\n    fn helper() -> u8 { return inherited(); }\n}\n");
    let v = t.json(&["check", "edit.zorn"], 0);
    let result = &v["result"];
    assert_eq!(result["kind"], "patch");
    assert_eq!(result["base"], "deadbeef");
    assert!(result.get("ir_hash").is_none() && result.get("state_type_hash").is_none(), "{v}");

    let run = t.run(&["check", "edit.zorn"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert!(run.stdout.contains("patch for cell counter parses"), "{}", run.stdout);
    assert!(run.stdout.contains("against a running process with `zorn verify`"), "{}", run.stdout);
}

#[test]
fn check_reports_every_error_in_source_order() {
    let t = Tmp::new("checkfail");
    let bad = t.write("bad.zorn", "struct S { x: u8 }\nfn f() -> u8 { return y; }\n");
    let v = t.json(&["check", bad.to_str().unwrap()], 1);
    let codes: Vec<&str> = v["diagnostics"].as_array().unwrap().iter().map(|d| d["code"].as_str().unwrap()).collect();
    assert_eq!(codes, ["E_CELL_COUNT", "E_UNKNOWN_NAME"]);
    assert_eq!(error_code(&v), "E_CELL_COUNT");
    let d = &v["diagnostics"][1];
    assert_eq!((d["span"]["line"].as_u64(), d["span"]["col"].as_u64()), (Some(2), Some(23)));

    let lex = t.write("lex.zorn", "struct S { x: u8 } @\n");
    let v = t.json(&["check", lex.to_str().unwrap()], 1);
    assert_eq!(error_code(&v), "E_LEX_UNEXPECTED_CHAR");

    let v = t.json(&["check", "missing.zorn"], 3);
    assert_eq!(error_code(&v), "E_IO");
}

#[test]
fn check_reports_invalid_utf8_at_the_original_file_offset() {
    let t = Tmp::new("utf8");
    std::fs::write(t.path("invalid.zorn"), b"// \xc3\xa9\xff\nstruct S { x: u8 }\n").unwrap();
    let reply = t.json(&["check", "invalid.zorn"], 1);
    assert_eq!(error_code(&reply), "E_LEX_INVALID_UTF8");
    let span = &reply["diagnostics"][0]["span"];
    assert_eq!(span["file"], "invalid.zorn");
    assert_eq!((&span["start"], &span["end"]), (&json!(5), &json!(6)));
    assert_eq!((&span["line"], &span["col"]), (&json!(1), &json!(5)));
}

#[test]
fn text_mode_renders_source_line_and_fix() {
    let t = Tmp::new("text");
    let bad = t.write("bad.zorn", "struct S { x: u8 }\nfn f() {}\n");
    let run = t.run(&["check", bad.to_str().unwrap()]);
    assert_eq!(run.code, Some(1));
    assert!(run.stderr.contains("error[E_PARSE_MISSING_RETURN_TYPE]"), "{}", run.stderr);
    assert!(run.stderr.contains("bad.zorn:2:8"), "{}", run.stderr);
    assert!(run.stderr.contains("2 | fn f() {}"), "{}", run.stderr);
    assert!(run.stderr.contains("= fix: Declare a void return type"), "{}", run.stderr);
    assert!(run.stderr.contains("replace 2:7 with ` -> void`"), "{}", run.stderr);
    assert!(run.stdout.is_empty());
}

#[test]
#[cfg(target_os = "linux")]
fn a_full_output_device_cannot_report_successful_pack() {
    let t = Tmp::new("full");
    std::fs::copy(fixture("counter.zorn"), t.path("counter.zorn")).unwrap();
    let project = t.write("counter.zornproj", r#"{"format":"zorn.project/v1","sources":["counter.zorn"]}"#);
    for mode in [vec!["pack"], vec!["--json", "pack"]] {
        let sink = std::fs::OpenOptions::new().write(true).open("/dev/full").unwrap();
        let run = Command::new(BIN).args(mode).arg(&project).stdout(sink).output().unwrap();
        assert_eq!(run.status.code(), Some(3), "{}", String::from_utf8_lossy(&run.stderr));
        assert!(String::from_utf8_lossy(&run.stderr).contains("error[E_IO]: cannot write stdout"));
    }
    let (writer, reader) = std::os::unix::net::UnixStream::pair().unwrap();
    drop(reader);
    let run = Command::new(BIN).arg("pack").arg(project).stdout(std::os::fd::OwnedFd::from(writer)).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
}

#[test]
fn usage_errors_exit_2() {
    let t = Tmp::new("usage");
    for args in [&["check"][..], &["check", "a.zorn", "b.zorn"], &["fmt", "x.zorn", "--check", "--write"], &["build", "x.zorn", "--frobnicate"],
        &["tick", "c", "abc"], &["patch", "c", "p.zorn", "--snapshot", "half"], &["rollback", "c", "--mode", "sideways"]] {
        let v = t.json(args, 2);
        assert_eq!(error_code(&v), "E_USAGE", "{args:?}: {v}");
    }
    let run = t.run(&["--json", "frobnicate"]);
    assert_eq!(run.code, Some(2));
    assert_eq!(error_code(&run.envelope("frobnicate")), "E_USAGE");
    let run = t.run(&["--json"]);
    assert_eq!(run.code, Some(2));
    assert_eq!(error_code(&run.envelope("")), "E_USAGE");
    t.json(&["help"], 0);
}

#[test]
fn configure_requires_one_positive_u32_tick_ms() {
    let t = Tmp::new("configure-usage");
    for args in [
        &["configure"][..],
        &["configure", "c"],
        &["configure", "c", "--tick-ms", "0"],
        &["configure", "c", "--tick-ms", "abc"],
        &["configure", "c", "--tick-ms", "4294967296"],
        &["configure", "c", "--tick-ms"],
        &["configure", "c", "--tick-ms", "1", "extra"],
    ] {
        let v = t.json(args, 2);
        assert_eq!(error_code(&v), "E_USAGE", "{args:?}: {v}");
    }
    // The launch bound is 1..=u32::MAX, and both ends pass usage validation.
    for raw in ["1", "4294967295"] {
        let v = t.json(&["configure", "absent", "--tick-ms", raw], 3);
        assert_eq!(error_code(&v), "E_TARGET_NOT_FOUND", "{raw}: {v}");
    }
    let help = t.json(&["help", "configure"], 0);
    assert_eq!((&help["result"]["name"], &help["result"]["usage"]),
        (&json!("configure"), &json!("zorn configure <target> --tick-ms N")), "{help}");
}

#[test]
fn fmt_check_write_and_print() {
    let t = Tmp::new("fmt");
    let ugly = t.write("ugly.zorn", "struct S{x:u8,}\n");
    let v = t.json(&["fmt", ugly.to_str().unwrap(), "--check"], 1);
    assert_eq!(error_code(&v), "E_FMT_DIFF");
    assert_eq!(v["error"]["details"]["canonical"], json!(false));
    assert_eq!(v["error"]["details"]["edits"].as_array().unwrap().len(), 1);
    assert_eq!(std::fs::read(&ugly).unwrap(), b"struct S{x:u8,}\n", "--check must not rewrite a noncanonical file");
    let v = t.json(&["fmt", ugly.to_str().unwrap()], 0);
    let text = v["result"]["text"].as_str().unwrap().to_string();
    assert_eq!(std::fs::read_to_string(&ugly).unwrap(), "struct S{x:u8,}\n", "printing does not write");
    for mode in [0o600, 0o640] {
        std::fs::write(&ugly, "struct S{x:u8,}\n").unwrap();
        std::fs::set_permissions(&ugly, std::fs::Permissions::from_mode(mode)).unwrap();
        let v = t.json(&["fmt", ugly.to_str().unwrap(), "--write"], 0);
        assert_eq!(v["result"]["changed"], json!(true));
        assert_eq!(std::fs::read_to_string(&ugly).unwrap(), text);
        assert_eq!(std::fs::metadata(&ugly).unwrap().permissions().mode() & 0o777, mode);
    }
    let checked = t.json(&["fmt", ugly.to_str().unwrap(), "--check"], 0);
    assert_eq!(checked["result"]["edits"], json!([]));
    assert_eq!(std::fs::read(&ugly).unwrap(), text.as_bytes(), "--check must not rewrite a canonical file");
    let v = t.json(&["fmt", fixture("counter.zorn").to_str().unwrap(), "--check"], 0);
    assert_eq!(v["result"]["canonical"], json!(true));
    // Text mode prints only the formatted program on stdout.
    let run = t.run(&["fmt", ugly.to_str().unwrap()]);
    assert_eq!(run.stdout, text);
}

#[test]
fn fmt_write_maximum_basename() {
    let t = Tmp::new("fmt-long");
    let file = t.write(&format!("{}.zorn", "x".repeat(250)), "struct S{x:u8,}\n");
    let path = file.to_str().unwrap();
    let expected = t.json(&["fmt", path], 0)["result"]["text"].as_str().unwrap().to_owned();
    let result = t.json(&["fmt", path, "--write"], 0);
    assert_eq!(result["result"]["file"], path);
    assert_eq!(std::fs::read_to_string(file).unwrap(), expected);
}

#[test]
fn fmt_check_reports_a_utf8_safe_edit_that_reproduces_the_output() {
    let t = Tmp::new("fmt-edits");
    for (index, source) in [
        "// café\nstruct S{x:u8,}\n// τέλος\n",
        "struct S { x: u8, } // λ",
        "// 🌿\n",
        "  // 雪\n",
    ].into_iter().enumerate() {
        let file = t.write(&format!("{index}.zorn"), source);
        let path = file.to_str().unwrap();
        let formatted = t.json(&["fmt", path], 0)["result"]["text"].as_str().unwrap().to_string();
        if source == formatted { continue; }
        let reply = t.json(&["fmt", path, "--check"], 1);
        assert_eq!(error_code(&reply), "E_FMT_DIFF");
        let edits = reply["error"]["details"]["edits"].as_array().unwrap();
        let [edit] = edits.as_slice() else { panic!("expected one replacement: {edits:?}") };
        let start = edit["start"].as_u64().unwrap() as usize;
        let end = edit["end"].as_u64().unwrap() as usize;
        assert!(start <= end && source.is_char_boundary(start) && source.is_char_boundary(end));
        let mut applied = source.to_string();
        applied.replace_range(start..end, edit["replacement"].as_str().unwrap());
        assert_eq!(applied, formatted);
        assert_eq!(std::fs::read_to_string(file).unwrap(), source);
    }
}

#[test]
fn fmt_prints_even_an_empty_canonical_file_verbatim() {
    let t = Tmp::new("fmt-empty");
    let file = t.write("empty.zorn", "");
    let path = file.to_str().unwrap();
    let canonical = t.json(&["fmt", path], 0)["result"]["text"].as_str().unwrap().to_string();
    assert_eq!(canonical, "");
    assert_eq!(t.run(&["fmt", path]).stdout, canonical);
}

#[test]
fn fmt_treats_global_flags_after_double_dash_as_filenames() {
    let t = Tmp::new("fmt-options");
    let text = std::fs::read_to_string(fixture("counter.zorn")).unwrap();
    for file in ["--json", "--socket-dir", "--socket-dir=other"] {
        t.write(file, &text);
        let run = t.run(&["fmt", "--", file]);
        assert_eq!(run.code, Some(0), "{file}: {}", run.stderr);
        assert_eq!(run.stdout, text);

        let run = t.run(&["fmt", "--json", "--", file]);
        assert_eq!(run.code, Some(0), "{file}: {}", run.stderr);
        let reply = run.envelope("fmt");
        assert_eq!(reply["result"]["file"], file);
        assert_eq!(reply["result"]["text"], text);
    }

    let run = t.run(&["--json", "fmt", "--socket-dir", "--", "--json"]);
    assert_eq!(run.code, Some(2));
    let reply = run.envelope("");
    assert_eq!(error_code(&reply), "E_USAGE");
    assert_eq!(reply["error"]["message"], "--socket-dir needs a directory");

    let reply = t.json(&["build", "-o", "--", "--json"], 2);
    assert_eq!(error_code(&reply), "E_USAGE");
    assert_eq!(reply["error"]["message"], "-o needs a value");
}

#[test]
fn fmt_write_preserves_symlink_chain() {
    let t = Tmp::new("fmt-link");
    let target = t.write("target.zorn", "struct S{x:u8,}\n");
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
    let inner = t.path("rt/inner.zorn");
    let outer = t.path("outer.zorn");
    symlink("../target.zorn", &inner).unwrap();
    symlink("rt/inner.zorn", &outer).unwrap();

    let args = ["fmt", outer.to_str().unwrap(), "--write"];
    let text = t.json(&["fmt", target.to_str().unwrap()], 0)["result"]["text"].clone();
    let reply = t.json(&args, 0);
    assert_eq!(reply["result"]["changed"], true);
    assert_eq!(reply["result"]["file"], args[1]);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), text.as_str().unwrap());
    assert_eq!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(std::fs::read_link(&inner).unwrap(), Path::new("../target.zorn"));
    assert_eq!(std::fs::read_link(&outer).unwrap(), Path::new("rt/inner.zorn"));
    assert_eq!(t.json(&args, 0)["result"]["changed"], false);

    std::fs::remove_file(&target).unwrap();
    assert_eq!(error_code(&t.json(&args, 3)), "E_IO");
    assert_eq!(std::fs::read_link(&outer).unwrap(), Path::new("rt/inner.zorn"));
    assert_eq!(std::fs::read_link(&inner).unwrap(), Path::new("../target.zorn"));
    assert!(!target.exists());
}

#[test]
fn ir_reports_canonical_ir_and_hashes() {
    let t = Tmp::new("ir");
    let counter = fixture("counter.zorn");
    let v = t.json(&["ir", counter.to_str().unwrap()], 0);
    let r = &v["result"];
    assert!(r["ir"].is_object() && r["manifest"]["ir_hash"] == r["ir_hash"], "{v}");
    assert_eq!(r["type_hashes"]["CounterState"], r["state_type_hash"]);
    assert!(r["fn_body_hashes"].as_object().unwrap().keys().any(|k| k == "counter.step"), "{v}");
    // Check text mode byte-for-byte, not by parsing away whitespace and key order: stdout is the
    // canonical ir.json of the bundle, with nothing added, so it hashes to ir_hash (DESIGN.md §3).
    let run = t.run(&["ir", counter.to_str().unwrap()]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert_eq!(run.stdout, r["ir"].to_string());
    assert_eq!(sha256_hex(run.stdout.as_bytes()), r["ir_hash"].as_str().unwrap());
    let bundle = t.path("ir.zornbundle");
    t.json(&["build", counter.to_str().unwrap(), "-o", bundle.to_str().unwrap()], 0);
    assert_eq!(std::fs::read(bundle.join("ir.json")).unwrap(), run.stdout.as_bytes());
    // The --json envelope stays one terminated line.
    let run = t.run(&["--json", "ir", counter.to_str().unwrap()]);
    assert!(run.stdout.ends_with("}\n") && run.stdout.lines().count() == 1, "{}", run.stdout);
    let v = t.json(&["ir", counter.to_str().unwrap(), "--pseudocode"], 0);
    assert!(v["result"]["pseudocode"].as_str().unwrap().contains("CounterState: 16 bytes"));
}

#[test]
fn ir_preserves_the_checked_hash_for_deep_expressions() {
    let t = Tmp::new("deep-ir");
    let mut source = std::fs::read_to_string(fixture("counter.zorn")).unwrap();
    source.push_str(&format!("\nfn f() -> i64 {{ return {}1; }}\n", "~".repeat(100)));
    t.write("deep.zorn", &source);
    let checked = t.json(&["check", "deep.zorn"], 0);
    let hash = checked["result"]["ir_hash"].as_str().unwrap();
    let plain = t.run(&["ir", "deep.zorn"]);
    assert_eq!(plain.code, Some(0), "{}", plain.stderr);
    assert_eq!(sha256_hex(plain.stdout.as_bytes()), hash);

    let json = t.run(&["--json", "ir", "deep.zorn"]);
    assert_eq!(json.code, Some(0), "{}", json.stdout);
    let envelope = zorn_ir::parse_json(json.stdout.as_bytes()).unwrap();
    assert_eq!(envelope["result"]["ir_hash"], hash);
    assert_eq!(envelope["result"]["ir"].to_string(), plain.stdout);
}

#[test]
fn build_writes_a_bundle() {
    let t = Tmp::new("build");
    for (flag, name) in [("-o", "short.zornbundle"), ("--out", "long.zornbundle")] {
        let out = t.path(name);
        let v = t.json(&["build", fixture("counter.zorn").to_str().unwrap(), flag, out.to_str().unwrap()], 0);
        let r = &v["result"];
        for key in ["ir_hash", "state_type_hash", "bundle_hash", "binary", "manifest", "dir"] { assert!(r[key].is_string(), "{key}: {v}"); }
        assert_eq!(Path::new(r["dir"].as_str().unwrap()), out);
        let binary = Path::new(r["binary"].as_str().unwrap());
        assert!(binary.starts_with(&out) && binary.is_file(), "{v}");
        let manifest: Value = serde_json::from_slice(&std::fs::read(out.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest["bundle_hash"], r["bundle_hash"]);
    }
    // The default output sits beside the source.
    let src = t.write("prog.zorn", &std::fs::read_to_string(fixture("counter.zorn")).unwrap());
    let v = t.json(&["build", src.to_str().unwrap()], 0);
    assert!(v["result"]["dir"].as_str().unwrap().ends_with("prog.zornbundle"), "{v}");
}

/// A C compiler that reports gcc's macros but fails every build, printing on stdout and stderr.
fn failing_cc(t: &Tmp) -> PathBuf {
    let cc = t.write("failing-cc", "#!/bin/sh\ncase \" $* \" in *\" -dM \"*) exec gcc \"$@\";; esac\n\
        echo 'compiler noise on stdout'\necho 'compiler noise on stderr' >&2\nexit 1\n");
    std::fs::set_permissions(&cc, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    cc
}

fn have_gcc() -> bool { Command::new("gcc").arg("--version").output().is_ok_and(|o| o.status.success()) }

#[test]
fn failed_native_build_keeps_stdout_clean() {
    if !have_gcc() { eprintln!("skipped: needs gcc"); return; }
    let t = Tmp::new("cc");
    let cc = failing_cc(&t);
    let cc = cc.to_str().unwrap();
    let v = t.json_env(&["build", fixture("counter.zorn").to_str().unwrap(), "-o", t.path("b").to_str().unwrap()], &[("CC", cc)], 1);
    assert_eq!(error_code(&v), "E_CC_FAILED");
    assert!(v["error"]["details"]["output"].as_str().unwrap().contains("compiler noise on stdout"), "{v}");
    // `run` stops before starting a host.
    let v = t.json_env(&["run", fixture("counter.zorn").to_str().unwrap(), "--detach"], &[("CC", cc)], 1);
    assert_eq!(error_code(&v), "E_CC_FAILED");
    t.assert_clean();
}

#[test]
fn missing_nm_does_not_publish_a_bundle() {
    let t = Tmp::new("no-nm");
    let path = std::env::var_os("PATH").unwrap();
    for name in ["gcc", "as", "ld", "objdump"] {
        let tool = std::env::split_paths(&path).map(|p| p.join(name)).find(|p| p.is_file()).expect(name);
        symlink(tool, t.path(name)).unwrap();
    }
    let v = t.json_env(&["build", fixture("counter.zorn").to_str().unwrap(), "-o", "out.zornbundle"],
        &[("CC", "gcc"), ("PATH", t.dir.to_str().unwrap())], 1);
    assert_eq!(error_code(&v), "E_CC_FAILED", "{v}");
    assert_eq!(v["error"]["details"]["tool"], "nm", "{v}");
    assert!(!t.path("out.zornbundle").exists());
}

/// A bundle destination that cannot be written is a filesystem failure (`E_IO`, exit 3), never a
/// compile failure, whether the directory cannot be created or a file cannot be staged or published.
#[test]
fn unwritable_bundle_destination_is_e_io() {
    let t = Tmp::new("bundle-io");
    let src = fixture("counter.zorn");
    let src = src.to_str().unwrap();
    let check = |v: &Value, path: &std::path::Path, action: &str| {
        assert_eq!(error_code(v), "E_IO", "{v}");
        assert_eq!(v["error"]["details"]["path"].as_str(), Some(path.to_str().unwrap()), "{v}");
        assert_eq!(v["error"]["details"]["action"].as_str(), Some(action), "{v}");
        assert!(v["error"]["details"]["os_error"].as_str().is_some_and(|s| !s.is_empty()), "{v}");
    };

    // `-o` names an existing regular file: the bundle directory cannot be created.
    let file = t.write("taken", "not a directory\n");
    let v = t.json(&["build", src, "-o", file.to_str().unwrap()], 3);
    check(&v, &file, "create");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "not a directory\n", "the file must be left alone");

    // The first staged file and the manifest published last are blocked by directories of the same name.
    for name in ["generated.c", "manifest.json"] {
        let out = t.path(&format!("blocked-{name}.zornbundle"));
        std::fs::create_dir_all(out.join(name).join("occupied")).unwrap();
        let v = t.json(&["build", src, "-o", out.to_str().unwrap()], 3);
        check(&v, &out.join(name), "write");
        // No temporary file is left behind in the destination.
        let leftovers: Vec<String> = std::fs::read_dir(&out).unwrap().filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with('.')).collect();
        assert!(leftovers.is_empty(), "{name}: {leftovers:?}");
    }

    // A writable destination still builds.
    let v = t.json(&["build", src, "-o", t.path("ok.zornbundle").to_str().unwrap()], 0);
    assert!(v["result"]["bundle_hash"].is_string(), "{v}");
}

// ---- explain --------------------------------------------------------------------------------

/// Every `E_…` code of the DESIGN.md §8.2 section (method tables and the paragraphs after them).
const DESIGN_8_2_CODES: &[&str] = &[
    "E_CELL_BUSY", "E_PATH_INVALID", "E_PATH_NONE", "E_LOAD_FAILED", "E_ABI_MISMATCH", "E_CELL_MISMATCH",
    "E_BUNDLE_MISMATCH", "E_PATCH_STALE_BASE", "E_STATE_HASH_MISMATCH", "E_IMPORT_UNAVAILABLE", "E_CAP_NOT_GRANTED",
    "E_MIGRATION_TRAP", "E_MIGRATION_TIMEOUT", "E_INVARIANT_VIOLATION", "E_PROBATION_TRAP", "E_PROBATION_TIMEOUT",
    "E_STORE_WRITE", "E_ROLLBACK_NEEDS_MIGRATION", "E_ROLLBACK_UNAVAILABLE", "E_NOT_PARKED", "E_NOT_PAUSED",
    "E_STEP_TRAP", "E_STEP_TIMEOUT", "E_UNIT_STALE_BASE", "E_EVAL_TRAP", "E_EVAL_TIMEOUT", "E_EXEC_TRAP",
    "E_EXEC_TIMEOUT", "E_NO_STORE", "E_BAD_REQUEST", "E_UNKNOWN_METHOD", "E_SHUTTING_DOWN", "E_OOM", "E_STATE_INVALID",
];

#[test]
fn design_8_2_fixture_matches_the_design() {
    let design = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../DESIGN.md")).unwrap();
    let start = design.find("### 8.2 NDJSON Wire Protocol").unwrap();
    let end = design[start..].find("### 8.3").unwrap() + start;
    let section = &design[start..end];
    let mut found: Vec<String> = Vec::new();
    let bytes = section.as_bytes();
    let mut i = 0;
    while let Some(p) = section[i..].find("E_") {
        let s = i + p;
        let mut e = s + 2;
        while e < bytes.len() && (bytes[e].is_ascii_uppercase() || bytes[e].is_ascii_digit() || bytes[e] == b'_') { e += 1; }
        let boundary = s == 0 || !(bytes[s - 1].is_ascii_alphanumeric() || bytes[s - 1] == b'_');
        if boundary && e > s + 2 && !found.iter().any(|f| f == &section[s..e]) { found.push(section[s..e].to_string()); }
        i = e;
    }
    found.retain(|c| c != "E_");
    let mut expected: Vec<String> = DESIGN_8_2_CODES.iter().map(|s| s.to_string()).collect();
    found.sort();
    expected.sort();
    assert_eq!(found, expected, "update DESIGN_8_2_CODES");
}

#[test]
fn explain_covers_every_table() {
    let t = Tmp::new("explain");
    let v = t.json(&["explain", "--list"], 0);
    let listed: std::collections::BTreeSet<String> = v["result"]["codes"].as_array().unwrap().iter()
        .map(|c| c["code"].as_str().unwrap().to_string()).collect();
    let tables = [zorn_syntax::DIAG_CODES, zorn_ir::DIAG_CODES, zorn_check::DIAG_CODES, zorn_codegen_c::DIAG_CODES];
    for info in tables.iter().flat_map(|t| t.iter()) { assert!(listed.contains(info.code), "explain lacks {}", info.code); }
    for rc in runtime_codes::RUNTIME_CODES { assert!(listed.contains(rc.code), "explain lacks {}", rc.code); }
    for code in DESIGN_8_2_CODES { assert!(listed.contains(*code), "explain lacks {code} of DESIGN.md §8.2"); }
    let design = include_str!("../../../../DESIGN.md");
    let (_, diagnostics) = design.split_once("\n### 8.4 Structured Diagnostics").unwrap();
    let (registry, _) = diagnostics.split_once("\n### 8.5").unwrap();
    for code in registry.lines().filter(|l| l.starts_with("| ")).flat_map(|l| l.split('`').skip(1).step_by(2))
        .filter(|s| s.starts_with("E_") || s.starts_with("W_") || s.starts_with("TRAP_")) {
        assert!(listed.contains(code), "explain lacks {code} of DESIGN.md §8.4");
    }
    for code in ["E_TARGET_NOT_FOUND", "E_TARGET_AMBIGUOUS", "E_TRANSPORT", "E_IO", "E_HOST_NOT_FOUND", "E_HOST_START",
        "E_HOST_EXIT", "E_FMT_DIFF", "E_USAGE", "E_INTERNAL"] {
        assert!(listed.contains(code), "explain lacks {code}");
    }
    // Every trap name, from the runtime header's name table.
    let header = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../runtime/include/zorn_rt.h")).unwrap();
    let traps: Vec<&str> = header.split('"').filter(|s| s.starts_with("TRAP_") && s.bytes().all(|b| b.is_ascii_uppercase() || b == b'_')).collect();
    assert!(traps.len() >= 13, "{traps:?}");
    for trap in traps { assert!(listed.contains(trap), "explain lacks {trap}"); }

    // Each code answers with its explanation and fix; case and the TRAP_ prefix are optional.
    let v = t.json(&["explain", "E_PATCH_STALE_BASE"], 0);
    let e = &v["result"]["entries"][0];
    assert!(e["explanation"].is_string() && e["fix"].is_string() && e["example"].is_string(), "{v}");
    let v = t.json(&["explain", "int_overflow"], 0);
    assert_eq!(v["result"]["code"], json!("TRAP_INT_OVERFLOW"));
    let v = t.json(&["explain", "E_NO_SUCH_THING"], 2);
    assert_eq!(error_code(&v), "E_USAGE");
    for (code, fields) in [
        ("E_PROTOCOL_VERSION", &["supported"][..]),
        ("E_TRANSFER_STATE", &["reason", "next_offset"][..]),
        ("E_TRANSFER_INVALID", &["reason"][..]),
        ("E_TRANSFER_LIMIT", &["resource", "limit"][..]),
        ("E_NAVIGATION_DENIED", &[][..]),
        ("E_NAVIGATION_STALE_BASE", &["expected", "actual"][..]),
        ("E_NAVIGATION_STALE_SELECTION", &["reason"][..]),
        ("E_EDIT_SCOPE_MISMATCH", &["requested", "resolved", "changed"][..]),
        ("E_EDIT_UNSUPPORTED", &["reason", "proposal"][..]),
    ] {
        let v = t.json(&["explain", code], 0);
        assert_eq!(v["result"]["code"], code);
        let entry = &v["result"]["entries"][0];
        for key in ["title", "explanation", "example", "fix"] {
            assert!(entry[key].as_str().is_some_and(|s| !s.trim().is_empty()), "{code}: {v}");
        }
        for field in fields {
            assert!(entry["explanation"].as_str().unwrap().contains(field), "{code}: missing {field}: {v}");
        }
    }
}

#[test]
fn explain_unused_variable_returns_warning_guidance() {
    let t = Tmp::new("warning");
    let v = t.json(&["explain", "W_UNUSED_VARIABLE"], 0);
    let entry = &v["result"]["entries"][0];
    assert_eq!(entry["code"], "W_UNUSED_VARIABLE");
    assert_eq!(entry["kind"], "warning");
    for key in ["title", "explanation", "example", "fix"] {
        assert!(entry[key].as_str().is_some_and(|s| !s.trim().is_empty()), "missing {key}: {v}");
    }
}

// ---- Scripted host --------------------------------------------------------------------------

type Handler = Box<dyn Fn(&str, &Value) -> Option<Value> + Send>;

/// An NDJSON server with a sidecar naming this test process. `handler` returns the reply to a
/// request (`None`: close the connection without replying).
fn scripted_host(t: &Tmp, cell: &str, handler: Handler) -> PathBuf {
    let pid = std::process::id();
    let socket = t.rt().join(format!("{cell}-{pid}.sock"));
    let listener = UnixListener::bind(&socket).unwrap();
    std::fs::write(t.rt().join(format!("{cell}-{pid}.json")),
        json!({"pid": pid, "cell_name": cell, "socket": socket, "started_at": 0, "project_dir": t.dir, "store_dir": null}).to_string()).unwrap();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(conn) = conn else { return };
            let mut writer = conn.try_clone().unwrap();
            for line in BufReader::new(conn).lines() {
                let Ok(line) = line else { break };
                let req: Value = serde_json::from_str(&line).unwrap();
                match handler(req["method"].as_str().unwrap(), &req["params"]) {
                    None => break,
                    Some(mut reply) => {
                        reply["v"] = json!(1);
                        reply["id"] = req["id"].clone();
                        writeln!(writer, "{reply}").unwrap();
                    }
                }
            }
        }
    });
    socket
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn ok(result: Value) -> Option<Value> { Some(json!({"ok": true, "result": result})) }

fn err(code: &str, details: Value) -> Option<Value> {
    Some(json!({"ok": false, "error": {"code": code, "message": format!("scripted {code}"), "details": details}}))
}

fn scripted_apply_host(
    t: &Tmp, patch: impl Fn(&Value) -> Option<Value> + Send + 'static,
) -> String {
    let ir = t.json(&["ir", fixture("counter.zorn").to_str().unwrap()], 0);
    let hash = ir["result"]["ir_hash"].as_str().unwrap().to_string();
    let source = json!({"format": "ir", "text": ir["result"]["ir"].to_string(), "ir_hash": hash});
    let inspect = json!({"generation": 1, "ir_hash": hash, "caps": {"granted": []}});
    scripted_host(t, "counter", Box::new(move |method, params| match method {
        "inspect" => ok(inspect.clone()),
        "source" => ok(source.clone()),
        "patch" => patch(params),
        _ => panic!("unexpected apply RPC {method}"),
    }));
    hash
}

#[test]
fn apply_rejects_missing_stale_and_conflicting_base() {
    let t = Tmp::new("apply-base");
    let hash = scripted_apply_host(&t, |_| panic!("an unanchored edit must not be submitted"));

    // These checks precede even reading the edited program.
    let mut args = vec!["apply", "counter", "missing.zorn"];
    let v = t.json(&args, 2);
    assert_eq!(error_code(&v), "E_APPLY_BASE_REQUIRED");
    assert_eq!(v["error"]["details"]["ir_hash"], hash);

    args.extend(["--base", "#deadbeef"]);
    let v = t.json(&args, 1);
    assert_eq!(error_code(&v), "E_PATCH_STALE_BASE");
    assert_eq!(v["error"]["details"]["expected"], hash);
    assert_eq!(v["error"]["details"]["actual"], "deadbeef");

    let v = t.json(&["apply", "counter", "missing.zorn", "--base", &hash, "--assume-current"], 2);
    assert_eq!(error_code(&v), "E_USAGE");
    let message = v["error"]["message"].as_str().unwrap();
    assert!(message.contains("--base") && message.contains("--assume-current"), "{v}");
}

#[test]
fn apply_emits_single_envelope_on_commit_and_refusal() {
    let t = Tmp::new("apply-json");
    let source = std::fs::read_to_string(fixture("counter.zorn")).unwrap();
    t.write("edited.zorn", &source.replace("s.count + s.step_size", "s.count + 2 * s.step_size"));
    let checked = t.json(&["check", "edited.zorn"], 0);
    let edited_hash = checked["result"]["ir_hash"].as_str().unwrap().to_string();
    let submitted_hash = edited_hash.clone();
    let base = scripted_apply_host(&t, move |p| {
        assert_eq!(p["ir_hash"], submitted_hash);
        assert!(Path::new(p["so_path"].as_str().unwrap()).is_file(), "{p}");
        match p["note"].as_str().unwrap() {
            "refuse" => err("E_PROBATION_TRAP", json!({"rolled_back": true})),
            "commit" => {
                assert!(p.get("base_generation").is_none(), "{p}");
                ok(json!({"old_gen": 1, "new_gen": 2, "migrated": false, "probation_ticks": 1}))
            }
            "pinned" => {
                assert_eq!(p["base_generation"], json!(1), "{p}");
                ok(json!({"old_gen": 1, "new_gen": 2, "migrated": false, "probation_ticks": 1}))
            }
            note => panic!("unexpected patch note {note}"),
        }
    });

    let v = t.json(&["apply", "counter", "edited.zorn", "--base", &base[..8], "--note", "refuse"], 4);
    assert_eq!(error_code(&v), "E_PROBATION_TRAP");
    assert_eq!(v["error"]["details"]["rolled_back"], true);
    assert_eq!(v["error"]["details"]["base_ir_hash"], base);

    let v = t.json(&["apply", "counter", "edited.zorn", "--base", &base[..8], "--note", "commit"], 0);
    assert_eq!(v["result"]["ir_hash"], edited_hash);
    assert_eq!(v["result"]["new_gen"], 2);
    assert_eq!(v["result"]["changed"], json!(["counter.step"]));

    let v = t.json(&["apply", "counter", "edited.zorn", "--base", &base[..8], "--note", "pinned", "--base-generation", "1"], 0);
    assert_eq!(v["result"]["ir_hash"], edited_hash);
}

/// A scripted host for a target whose live program has no native imports, with a chosen
/// `caps.granted` list and `native_adapter_patch` field.
fn scripted_native_apply_host(t: &Tmp, granted: Vec<&'static str>, capability: Value) -> String {
    let ir = t.json(&["ir", fixture("counter.zorn").to_str().unwrap()], 0);
    let hash = ir["result"]["ir_hash"].as_str().unwrap().to_string();
    let source = json!({"format": "ir", "text": ir["result"]["ir"].to_string(), "ir_hash": hash});
    let inspect = json!({"generation": 1, "ir_hash": hash, "caps": {"granted": granted}, "native_adapter_patch": capability});
    scripted_host(t, "counter", Box::new(move |method, _| match method {
        "inspect" => ok(inspect.clone()),
        "source" => ok(source.clone()),
        other => panic!("unexpected apply RPC {other}"),
    }));
    hash
}

fn native_project(t: &Tmp) -> PathBuf {
    t.write("main.zorn", &std::fs::read_to_string(fixture("counter.zorn")).unwrap());
    t.write("math.c", "int twice(int x) { return 2 * x; }\n");
    t.write("app.zornproj", r#"{"format":"zorn.project/v3","sources":["main.zorn"],"native":{"sources":["math.c"],"libraries":[]}}"#)
}

#[test]
fn apply_checks_base_generation_before_reading_the_edit() {
    let t = Tmp::new("apply-generation");
    let base = scripted_apply_host(&t, |_| panic!("a stale generation must not be submitted"));
    let v = t.json(&["apply", "counter", "missing.zorn", "--base", &base[..8], "--base-generation", "2"], 1);
    assert_eq!(error_code(&v), "E_PATCH_STALE_BASE");
    assert_eq!(v["error"]["details"], json!({"active_generation": 1, "request_generation": 2}));
    // A current generation passes the guard and reaches the ordinary read failure.
    let v = t.json(&["apply", "counter", "missing.zorn", "--base", &base[..8], "--base-generation", "1"], 3);
    assert_eq!(error_code(&v), "E_IO");
}

#[test]
fn joint_apply_refuses_old_hosts_and_untrusted_targets_before_building_native() {
    let t = Tmp::new("native-patch-old-host");
    let project = native_project(&t);
    let base = scripted_native_apply_host(&t, vec!["native"], Value::Null);
    let v = t.json(&["apply", "counter", project.to_str().unwrap(), "--base", &base[..8], "--allow-native"], 2);
    assert_eq!(error_code(&v), "E_USAGE");
    assert_eq!(v["error"]["details"]["reason"], "native_adapter_patch_unsupported");

    let t = Tmp::new("native-patch-untrusted");
    let project = native_project(&t);
    let base = scripted_native_apply_host(&t, vec![], json!(true));
    let v = t.json(&["apply", "counter", project.to_str().unwrap(), "--base", &base[..8], "--allow-native"], 2);
    assert_eq!(error_code(&v), "E_USAGE");
    assert_eq!(v["error"]["details"]["reason"], "native_target_required");
}

fn native_counter_project(t: &Tmp) -> PathBuf {
    t.write("main.zorn", r#"extern "C" fn twice(x: i32) caps [native] -> i32;
struct S { n: i32 }
cell counter { state: S; caps: [native]; }
fn counter.init() -> S { return S { n: 1 }; }
fn counter.step(inout s: S, dt: f64) caps [native] -> void { s.n = twice(s.n); }
"#);
    t.write("math.c", "int twice(int x) { return 2 * x; }\n");
    t.write("app.zornproj", r#"{"format":"zorn.project/v3","sources":["main.zorn"],"native":{"sources":["math.c"],"libraries":[]}}"#)
}

/// The live program the scripted host serves, checked with the project's own import registry.
fn checked_native_source(project: &Path) -> (String, Value) {
    let mut ctx = zorn_cli::output::Ctx::new(true, None);
    let (ast, native) = zorn_cli::pipeline::parse_build_input(&mut ctx, project.to_str().unwrap(), None).unwrap();
    let (ir, _) = zorn_cli::pipeline::check_build_input(&mut ctx, ast, native.as_ref()).unwrap();
    let fin = zorn_cli::pipeline::finalize(&ir).unwrap();
    let source = json!({"format": "ir", "text": String::from_utf8(fin.ir_json).unwrap(), "ir_hash": fin.ir_hash});
    (fin.ir_hash, source)
}

fn scripted_native_checked_host(t: &Tmp, hash: String, source: Value,
    patch: impl Fn(&Value) -> Option<Value> + Send + 'static,
) {
    let inspect = json!({"generation": 1, "ir_hash": hash, "caps": {"granted": ["native"]}, "native_adapter_patch": true});
    scripted_host(t, "counter", Box::new(move |method, params| match method {
        "inspect" => ok(inspect.clone()),
        "source" => ok(source.clone()),
        "patch" => patch(params),
        other => panic!("unexpected apply RPC {other}"),
    }));
}

#[test]
fn joint_apply_stages_the_replacement_adapter_with_the_patch() {
    let t = Tmp::new("native-patch-joint");
    let project = native_counter_project(&t);
    let (base, source) = checked_native_source(&project);
    let held = base.clone();
    t.write("main.zorn", r#"extern "C" fn twice(x: i32) caps [native] -> i32;
struct S { n: i32 }
cell counter { state: S; caps: [native]; }
fn counter.init() -> S { return S { n: 1 }; }
fn counter.step(inout s: S, dt: f64) caps [native] -> void { s.n = twice(s.n) + 1; }
"#);
    scripted_native_checked_host(&t, base.clone(), source, move |p| {
        assert_eq!(p["base_ir_hash"], held, "{p}");
        assert_eq!(p["base_generation"], json!(1), "{p}");
        assert_ne!(p["ir_hash"], held, "{p}");
        assert!(Path::new(p["so_path"].as_str().unwrap()).is_file(), "{p}");
        assert!(Path::new(p["native_adapter_path"].as_str().unwrap()).is_file(), "{p}");
        ok(json!({"old_gen": 1, "new_gen": 2, "migrated": false, "probation_ticks": 1}))
    });
    let v = t.json(&["apply", "counter", project.to_str().unwrap(), "--base", &base[..8], "--allow-native"], 0);
    assert_eq!(v["result"]["changed"], json!(["counter.step"]));
    assert_eq!(v["result"]["native_adapter"], true);
    assert!(v["result"].get("native_adapter_only").is_none(), "{v}");
}

#[test]
fn joint_apply_installs_an_adapter_only_change_as_the_same_program() {
    let t = Tmp::new("native-patch-adapter-only");
    let project = native_counter_project(&t);
    let (base, source) = checked_native_source(&project);
    let held = base.clone();
    // The Zorn program is unchanged; only the trusted C implementation differs.
    t.write("math.c", "int twice(int x) { return 3 * x; }\n");
    scripted_native_checked_host(&t, base.clone(), source, move |p| {
        assert_eq!(p["ir_hash"], held, "{p}");
        assert_eq!(p["base_ir_hash"], held, "{p}");
        assert_eq!(p["base_generation"], json!(1), "{p}");
        assert!(Path::new(p["native_adapter_path"].as_str().unwrap()).is_file(), "{p}");
        ok(json!({"old_gen": 1, "new_gen": 2, "migrated": false, "probation_ticks": 1}))
    });
    let v = t.json(&["apply", "counter", project.to_str().unwrap(), "--base", &base[..8], "--allow-native", "--dry-run"], 0);
    assert_eq!(v["result"]["changed"], json!([]));
    assert_eq!(v["result"]["native_adapter_only"], true);
    let v = t.json(&["apply", "counter", project.to_str().unwrap(), "--base", &base[..8], "--allow-native"], 0);
    assert_eq!(v["result"]["ir_hash"], base);
    assert_eq!(v["result"]["changed"], json!([]));
    assert_eq!(v["result"]["native_adapter_only"], true);
}

/// DESIGN.md §7.8: an uncertain journal append or sync is neither a commit nor a rollback. `patch`
/// and `apply` keep the host's `indeterminate: true` and claim no `rolled_back` value, while a gate
/// refusal stays a definite `false` and a rolled-back trial a definite `true`.
#[test]
fn patch_and_apply_preserve_definite_and_indeterminate_outcomes() {
    let t = Tmp::new("outcomes");
    let source = std::fs::read_to_string(fixture("counter.zorn")).unwrap();
    t.write("edited.zorn", &source.replace("s.count + s.step_size", "s.count + 2 * s.step_size"));
    let base = scripted_apply_host(&t, |p| match p["note"].as_str().unwrap() {
        "gate" => err("E_PATCH_STALE_BASE", json!({"expected": "x", "actual": "y"})),
        "veto" => err("E_STORE_WRITE", json!({})),
        "trial" => err("E_PROBATION_TRAP", json!({"rolled_back": true, "fault": {"trap": "TRAP_INT_OVERFLOW"}})),
        "uncertain" => err("E_STORE_WRITE", json!({"indeterminate": true})),
        "drop" => None,
        note => panic!("unexpected patch note {note}"),
    });
    let socket = t.rt().join(format!("counter-{}.sock", std::process::id()));
    let inspect = json!({"ir_hash": base});
    let patch = t.write("step3.zorn", &template(&std::fs::read_to_string(fixture("patch_step3.zorn")).unwrap(), &inspect));
    let patch = patch.to_str().unwrap();
    let patch_hash = t.json(&["verify", "counter", patch], 0)["result"]["ir_hash"].as_str().unwrap().to_string();
    let apply_hash = t.json(&["check", "edited.zorn"], 0)["result"]["ir_hash"].as_str().unwrap().to_string();

    let runs: [(&str, Vec<&str>, &str); 2] = [
        ("patch", vec!["patch", "counter", patch], &patch_hash),
        ("apply", vec!["apply", "counter", "edited.zorn", "--base", &base], &apply_hash),
    ];
    for (command, args, ir_hash) in runs {
        let hashes = json!({"ir_hash": ir_hash, "base_ir_hash": base});
        let with = |extra: Value| {
            let mut d = hashes.clone();
            for (k, v) in extra.as_object().unwrap() { d[k] = v.clone(); }
            d
        };
        let cases = [
            ("gate", 4, "E_PATCH_STALE_BASE", with(json!({"expected": "x", "actual": "y", "rolled_back": false}))),
            ("veto", 4, "E_STORE_WRITE", with(json!({"rolled_back": false}))),
            ("trial", 4, "E_PROBATION_TRAP", with(json!({"rolled_back": true, "fault": {"trap": "TRAP_INT_OVERFLOW"}}))),
            ("uncertain", 4, "E_STORE_WRITE", with(json!({"indeterminate": true}))),
        ];
        for (note, exit, code, details) in cases {
            let mut argv = args.clone();
            argv.extend(["--note", note]);
            let v = t.json(&argv, exit);
            let diagnostics = v["diagnostics"].clone();
            assert!(diagnostics.as_array().unwrap().iter().all(|d| d["severity"] == "warning"), "{v}");
            assert_eq!(v, json!({
                "ok": false, "command": command, "diagnostics": diagnostics,
                "error": {"code": code, "message": format!("scripted {code}"), "details": details},
            }), "{command} {note}");
        }

        // Transport loss after sending is not a refusal either: exit 3, outcome unknown, no rollback claim.
        let mut argv = args.clone();
        argv.extend(["--note", "drop"]);
        let v = t.json(&argv, 3);
        assert_eq!(error_code(&v), "E_TRANSPORT", "{v}");
        assert_eq!(v["error"]["details"], with(json!({"socket": socket, "method": "patch", "sent": true, "outcome": "unknown"})), "{v}");
        assert!(v["error"]["message"].as_str().unwrap().contains("may or may not have taken effect"), "{v}");
    }
}

#[test]
fn transport_failure_does_not_claim_a_revert() {
    let t = Tmp::new("transport");
    scripted_host(&t, "drop", Box::new(|method, _| match method {
        "pause" => ok(json!({"status": "paused", "tick": 7})),
        _ => None,
    }));
    t.json(&["pause", "drop"], 0);
    for args in [&["tick", "drop", "2"][..], &["resume", "drop"], &["stop", "drop"]] {
        let v = t.json(args, 3);
        assert_eq!(error_code(&v), "E_TRANSPORT", "{v}");
        assert_eq!(v["error"]["details"]["sent"], json!(true));
        assert_eq!(v["error"]["details"]["outcome"], json!("unknown"));
        let message = v["error"]["message"].as_str().unwrap();
        assert!(message.contains("may or may not have taken effect"), "{message}");
        assert!(!v["error"]["details"].as_object().unwrap().contains_key("rolled_back"), "{v}");
    }
}

#[test]
fn malformed_acknowledgements_leave_the_mutation_outcome_unknown() {
    let t = Tmp::new("bad-ack");
    let socket = t.path("host.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let replies = [
        json!({"v":2,"ok":true,"result":{}}), json!({"ok":true,"result":{}}),
        json!({"v":1,"ok":true}), json!({"v":1,"ok":true,"result":null}),
        json!({"v":1,"ok":true,"result":{},"error":null}),
        json!({"v":1,"ok":false}), json!({"v":1,"ok":false,"error":{"code":"E_BUSY","message":"busy"}}),
        json!({"v":1,"ok":false,"error":{"code":"E_BUSY","message":"busy","details":{}},"result":{}}),
    ];
    let count = replies.len();
    let host = std::thread::spawn(move || {
        for mut reply in replies {
            let (mut conn, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&conn).read_line(&mut line).unwrap();
            let req: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(req["method"], "tick");
            reply["id"] = req["id"].clone();
            writeln!(conn, "{reply}").unwrap();
        }
    });
    for _ in 0..count {
        let v = t.json(&["tick", socket.to_str().unwrap(), "1"], 3);
        assert_eq!(error_code(&v), "E_TRANSPORT");
        assert_eq!(v["error"]["details"]["outcome"], "unknown");
        assert!(v["error"]["details"].get("rolled_back").is_none());
    }
    host.join().unwrap();
}

#[test]
fn host_refusals_exit_4_with_details() {
    let t = Tmp::new("refuse");
    scripted_host(&t, "gate", Box::new(|method, params| match method {
        "tick" => err("E_NOT_PAUSED", json!({})),
        "rollback" => err("E_ROLLBACK_UNAVAILABLE", json!({"generation": params["generation"]})),
        "state" => {
            assert_eq!(params, &json!({"path": "parts[3].pos", "limit": 5, "offset": 2, "depth": 1}));
            err("E_PATH_NONE", json!({"path": params["path"]}))
        }
        _ => err("E_CELL_BUSY", json!({"timeout_ms": 5000})),
    }));
    assert_eq!(error_code(&t.json(&["tick", "gate"], 4)), "E_NOT_PAUSED");
    let v = t.json(&["rollback", "gate", "--gen", "9"], 4);
    assert_eq!((error_code(&v), &v["error"]["details"]["generation"]), ("E_ROLLBACK_UNAVAILABLE", &json!(9)));
    let v = t.json(&["state", "gate", "--path", "parts[3].pos", "--limit", "5", "--offset", "2", "--depth", "1"], 4);
    assert_eq!(error_code(&v), "E_PATH_NONE");
    assert_eq!(error_code(&t.json(&["inspect", "gate"], 4)), "E_CELL_BUSY");
}

/// A failed `tick` is not transactional (DESIGN.md §7.5): the CLI exits 4 and
/// passes `ticks_run` and the fault through unchanged, without claiming a revert.
#[test]
fn tick_fault_exits_4_with_completed_steps() {
    let t = Tmp::new("tickfault");
    scripted_host(&t, "stepper", Box::new(|method, params| match method {
        "tick" => {
            assert_eq!(params, &json!({"count": 3}));
            err("E_INVARIANT_VIOLATION", json!({"ticks_run": 1, "fault": {
                "kind": "invariant", "phase": "step", "tick": 9, "gen": 2,
                "invariant_index": 0, "invariant": "state.count >= 0"}}))
        }
        _ => None,
    }));
    let v = t.json(&["tick", "stepper", "3"], 4);
    assert_eq!(error_code(&v), "E_INVARIANT_VIOLATION", "{v}");
    let details = &v["error"]["details"];
    assert_eq!((&details["ticks_run"], &details["fault"]["tick"]), (&json!(1), &json!(9)), "{v}");
    assert_eq!(details["fault"]["phase"], json!("step"), "{v}");
    assert!(!details.as_object().unwrap().contains_key("rolled_back"), "{v}");
}

#[test]
fn configure_sends_tick_ms_and_routes_host_refusals() {
    let t = Tmp::new("configure-rpc");
    scripted_host(&t, "cfg", Box::new(|method, params| match method {
        "configure" => {
            assert_eq!(params, &json!({"tick_ms": 40}));
            ok(json!({"tick_ms": params["tick_ms"].clone()}))
        }
        _ => None,
    }));
    let v = t.json(&["configure", "cfg", "--tick-ms", "40"], 0);
    assert_eq!(v["result"], json!({"tick_ms": 40}), "{v}");
    let v = t.run(&["configure", "cfg", "--tick-ms", "40"]);
    assert_eq!((v.code, v.stdout.as_str()), (Some(0), "tick_ms: 40\n"), "{}", v.stderr);

    scripted_host(&t, "busy", Box::new(|method, params| match method {
        "configure" => {
            assert_eq!(params, &json!({"tick_ms": 1}));
            err("E_BAD_REQUEST", json!({"reason": "tick_ms"}))
        }
        _ => None,
    }));
    let v = t.json(&["configure", "busy", "--tick-ms", "1"], 4);
    assert_eq!(error_code(&v), "E_BAD_REQUEST", "{v}");
    assert_eq!(v["error"]["details"]["reason"], json!("tick_ms"), "{v}");
}

#[test]
fn target_resolution_skips_discovery_for_socket_paths() {
    let t = Tmp::new("socket-path");
    let socket = scripted_host(&t, "direct", Box::new(|method, _| {
        assert_eq!(method, "inspect");
        ok(json!({"status": "paused"}))
    }));
    let not_dir = t.write("not-a-directory", "");
    let dir = not_dir.to_str().unwrap();
    let relative = socket.strip_prefix(&t.dir).unwrap();
    for path in [&*socket, relative] {
        let v = t.json(&["inspect", path.to_str().unwrap(), "--socket-dir", dir], 0);
        assert_eq!(v["result"]["status"], json!("paused"));
    }
    let missing = t.json(&["inspect", "rt/missing.sock", "--socket-dir", dir], 3);
    assert_eq!(error_code(&missing), "E_TARGET_NOT_FOUND");
    let by_name = t.json(&["inspect", "direct", "--socket-dir", dir], 3);
    assert_eq!(error_code(&by_name), "E_IO");
}

#[test]
fn target_resolution() {
    let t = Tmp::new("targets");
    let reply: fn(&str, &Value) -> Option<Value> = |_, _| ok(json!({"interrupted": false}));
    let socket = scripted_host(&t, "solo", Box::new(reply));
    let pid = std::process::id().to_string();
    // Name, <name>-<pid>, pid and socket path all reach the same process.
    for target in ["solo".to_string(), format!("solo-{pid}"), pid.clone(), socket.to_string_lossy().into_owned()] {
        let v = t.json(&["interrupt", &target], 0);
        assert_eq!(v["result"]["interrupted"], json!(false));
    }
    let v = t.json(&["inspect", "nobody"], 3);
    assert_eq!(error_code(&v), "E_TARGET_NOT_FOUND");
    assert_eq!(v["error"]["details"]["running"][0]["cell_name"], json!("solo"), "lists what is running: {v}");
    let v = t.json(&["inspect", "1"], 3);
    assert_eq!(error_code(&v), "E_TARGET_NOT_FOUND");

    // A dead pid with a stale sidecar and socket: ignored by resolution, reaped by list.
    let mut child = Command::new("true").spawn().unwrap();
    let dead = child.id();
    child.wait().unwrap();
    let stale_sidecar = t.rt().join(format!("solo-{dead}.json"));
    let stale_socket = t.rt().join(format!("solo-{dead}.sock"));
    std::fs::write(&stale_sidecar, json!({"pid": dead, "cell_name": "solo", "socket": stale_socket}).to_string()).unwrap();
    std::fs::write(&stale_socket, "").unwrap();
    std::fs::write(t.rt().join(format!("solo-{dead}.log")), "old log").unwrap();
    t.json(&["interrupt", "solo"], 0);
    let v = t.json(&["inspect", &format!("solo-{dead}")], 3);
    assert_eq!(error_code(&v), "E_TARGET_NOT_FOUND");
    let v = t.json(&["list"], 0);
    assert_eq!(v["result"]["processes"].as_array().unwrap().len(), 1, "{v}");
    assert!(!stale_sidecar.exists() && !stale_socket.exists() && !t.rt().join(format!("solo-{dead}.log")).exists());

    // A second process of the same cell makes the name ambiguous.
    let mut other = Command::new("sleep").arg("30").spawn().unwrap();
    let other_socket = t.rt().join(format!("solo-{}.sock", other.id()));
    let _listener = UnixListener::bind(&other_socket).unwrap();
    std::fs::write(t.rt().join(format!("solo-{}.json", other.id())),
        json!({"pid": other.id(), "cell_name": "solo", "socket": other_socket}).to_string()).unwrap();
    let v = t.json(&["inspect", "solo"], 3);
    assert_eq!(error_code(&v), "E_TARGET_AMBIGUOUS");
    assert_eq!(v["error"]["details"]["candidates"].as_array().unwrap().len(), 2);
    t.json(&["interrupt", &format!("solo-{pid}")], 0);
    other.kill().unwrap();
    other.wait().unwrap();
    std::fs::remove_file(t.rt().join(format!("solo-{}.json", other.id()))).unwrap();
}

#[test]
fn socket_dir_option_selects_the_runtime_directory() {
    let t = Tmp::new("sockdir");
    let reply: fn(&str, &Value) -> Option<Value> = |_, _| ok(json!({"entries": []}));
    scripted_host(&t, "elsewhere", Box::new(reply));
    let other = t.path("empty");
    std::fs::create_dir(&other).unwrap();
    let v = t.json(&["list", "--socket-dir", other.to_str().unwrap()], 0);
    assert_eq!(v["result"]["processes"], json!([]));
    let v = t.json(&["--socket-dir", t.rt().to_str().unwrap(), "history", "elsewhere"], 0);
    assert_eq!(v["result"]["entries"], json!([]));
}

// ---- Production host ------------------------------------------------------------------------

/// Starts the counter detached. `None` when the host's profile is not admitted (tk-53b022).
fn start(t: &Tmp, file: &str, extra: &[&str]) -> Option<Value> {
    let path = fixture(file);
    let mut args = vec!["--json", "run", path.to_str().unwrap(), "--detach"];
    args.extend_from_slice(extra);
    let run = t.run(&args);
    let v = run.envelope("run");
    if v["ok"] == json!(true) {
        assert_eq!(run.code, Some(0));
        return Some(v["result"].clone());
    }
    assert_eq!(run.code, Some(4), "{v}\nstderr: {}", run.stderr);
    assert_eq!(error_code(&v), "E_TARGET_UNSUPPORTED", "{v}");
    assert_eq!(v["error"]["details"]["reason"], json!("native_stack_unqualified"), "{v}");
    None
}

fn skip_note() {
    eprintln!("skipped: the zorn-host profile is not admitted (E_TARGET_UNSUPPORTED, tk-53b022); live CLI tests run once it is");
}

#[test]
fn launch_failures_leave_nothing_behind() {
    let t = Tmp::new("launch");
    // A host flag the host rejects: its structured usage error, exit 2, no process left.
    let v = t.json(&["run", fixture("counter.zorn").to_str().unwrap(), "--detach", "--tick-ms", "0"], 2);
    assert_eq!(error_code(&v), "E_USAGE", "{v}");
    assert_eq!(v["error"]["details"]["flag"], json!("--tick-ms"), "{v}");
    t.assert_clean();
    // The unqualified production host refuses before loading the cell; or, admitted, it starts.
    match start(&t, "counter.zorn", &[]) {
        None => {}
        Some(r) => { t.json(&["stop", r["id"].as_str().unwrap()], 0); }
    }
    t.assert_clean();
    // A missing host binary.
    let v = t.json_env(&["run", fixture("counter.zorn").to_str().unwrap(), "--detach"], &[("ZORN_HOST", "/nonexistent/zorn-host")], 3);
    assert_eq!(error_code(&v), "E_HOST_NOT_FOUND");
    // A host that dies without a ready line or a structured error.
    let fake = t.write("dying-host", "#!/bin/sh\necho 'not json' >&2\nexit 7\n");
    std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    for mode in [&["--detach"][..], &[]] {
        let mut args = vec!["run".to_string(), fixture("counter.zorn").to_str().unwrap().to_string()];
        args.extend(mode.iter().map(|s| s.to_string()));
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let v = t.json_env(&args, &[("ZORN_HOST", fake.to_str().unwrap())], 3);
        assert_eq!(error_code(&v), "E_HOST_START", "{v}");
        assert_eq!(v["error"]["details"]["host_exit"]["code"], json!(7));
    }
    t.assert_clean();
}

#[test]
fn foreground_host_exit_after_ready_reports_host_exit() {
    let t = Tmp::new("host-exit");
    let fake = t.write("exiting-host", "#!/bin/sh\n\
        printf '{\"ready\":true,\"pid\":%s,\"cell_name\":\"counter\",\"socket\":\"unused.sock\"}\\n' \"$$\"\n\
        echo 'unstructured host failure' >&2\n\
        exit 7\n");
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    // The launcher needs an existing .so path, but the scripted host never loads it.
    t.write("counter.so", "");
    let v = t.json_env(&["run", "counter.so"], &[("ZORN_HOST", fake.to_str().unwrap())], 3);
    assert_eq!(error_code(&v), "E_HOST_EXIT");
    assert_eq!(v["error"]["details"]["host_exit"], json!({"code": 7, "signal": null}));
    assert_eq!(v["error"]["details"]["cell_name"], "counter");
    assert_eq!(v["error"]["details"]["stderr"], json!(["unstructured host failure"]));
    t.assert_clean();
}

// ---- Live suite (real bundles, real host) ----------------------------------------------------

#[test]
fn live_counter_lifecycle() {
    let t = Tmp::new("live");
    let Some(started) = start(&t, "counter.zorn", &["--paused"]) else { return skip_note() };
    let id = started["id"].as_str().unwrap().to_string();
    let id = id.as_str();
    assert!(started["ir_hash"].as_str().unwrap().starts_with("9ab4e20b"));

    let v = t.json(&["list"], 0);
    assert_eq!(v["result"]["processes"][0]["id"], json!(id));
    let v = t.json(&["inspect", "counter", "--brief"], 0);
    assert_eq!(v["result"]["status"], json!("paused"));
    assert!(v["result"].get("manifest").is_none());
    let v = t.json(&["tick", "counter", "420"], 0);
    assert_eq!(v["result"]["tick"], json!(420));
    let v = t.json(&["state", "counter"], 0);
    assert_eq!(v["result"]["value"], json!({"count": 420, "step_size": 1}));
    let v = t.json(&["state", "counter", "--path", "count"], 0);
    assert_eq!(v["result"]["value"], json!(420));
    assert_eq!(error_code(&t.json(&["state", "counter", "--path", "nope"], 4)), "E_PATH_INVALID");
    assert_eq!(t.json(&["resume", "counter"], 0)["result"]["status"], json!("running"));
    t.json(&["pause", "counter"], 0);
    // The cell ran between resume and pause.
    let count0 = t.json(&["state", "counter", "--path", "count"], 0)["result"]["value"].as_i64().unwrap();
    assert!(count0 >= 420);
    let v = t.json(&["interrupt", "counter"], 0);
    assert_eq!(v["result"]["interrupted"], false, "no step is running while paused");

    // source round trip: the canonical text checks and reproduces ir_hash.
    let src = t.run(&["source", "counter"]);
    assert_eq!(src.code, Some(0));
    let file = t.write("live.zorn", &src.stdout);
    let v = t.json(&["check", file.to_str().unwrap()], 0);
    assert_eq!(v["result"]["ir_hash"], started["ir_hash"]);
    let v = t.json(&["source", "counter", "--ir"], 0);
    assert_eq!(v["result"]["format"], json!("ir"));
    // Text mode prints the live ir.json byte for byte: it hashes to the running ir_hash and equals
    // the canonical IR of the same program.
    let live_ir = t.run(&["source", "counter", "--ir"]);
    assert_eq!(live_ir.code, Some(0), "{}", live_ir.stderr);
    assert_eq!(live_ir.stdout, v["result"]["text"].as_str().unwrap());
    assert_eq!(sha256_hex(live_ir.stdout.as_bytes()), started["ir_hash"].as_str().unwrap());
    assert_eq!(live_ir.stdout, t.run(&["ir", fixture("counter.zorn").to_str().unwrap()]).stdout);

    // verify changes nothing; a verifier rejection is exit 1 and submits nothing.
    let inspect = t.json(&["inspect", "counter"], 0)["result"].clone();
    let v2 = t.write("v2.zorn", &template(&std::fs::read_to_string(fixture("patch_v2.zorn")).unwrap(), &inspect));
    let before_state = t.json(&["state", "counter"], 0);
    let before_history = t.json(&["history", "counter"], 0);
    let v = t.json(&["verify", "counter", v2.to_str().unwrap()], 0);
    assert_eq!(v["result"]["migrates"], json!(true));
    assert_eq!(t.json(&["state", "counter"], 0)["result"], before_state["result"]);
    assert_eq!(t.json(&["history", "counter"], 0)["result"], before_history["result"]);
    let rejected = t.write("rej.zorn", &template(&std::fs::read_to_string(fixture("patch_rejected.zorn")).unwrap(), &inspect));
    let v = t.json(&["patch", "counter", rejected.to_str().unwrap()], 1);
    assert_eq!(error_code(&v), "E_UNKNOWN_NAME");
    assert_eq!(t.json(&["inspect", "counter", "--brief"], 0)["result"]["generation"], json!(1));

    // A committed migrating patch (DESIGN.md §4.6): exit 0, count kept, multiplier added.
    let v = t.json(&["patch", "counter", v2.to_str().unwrap(), "--note", "v2"], 0);
    assert_eq!((v["result"]["old_gen"].as_u64(), v["result"]["new_gen"].as_u64(), &v["result"]["migrated"]), (Some(1), Some(2), &json!(true)));
    let state = t.json(&["state", "counter"], 0)["result"]["value"].clone();
    assert_eq!((state["multiplier"].as_i64(), state["step_size"].as_i64()), (Some(2), Some(1)), "{state}");
    assert_eq!(state["count"].as_i64(), Some(count0 + 2), "one probation tick at step 2");

    // source round trip after the migrating patch.
    let src = t.run(&["source", "counter"]);
    let file = t.write("live2.zorn", &src.stdout);
    let after = t.json(&["inspect", "counter", "--brief"], 0)["result"].clone();
    assert_eq!(t.json(&["check", file.to_str().unwrap()], 0)["result"]["ir_hash"], after["ir_hash"]);

    // The same patch again: its base is stale; exit 1 with the correct hash as a fix.
    let v = t.json(&["verify", "counter", v2.to_str().unwrap()], 1);
    let d = v["diagnostics"].as_array().unwrap().iter().find(|d| d["code"] == json!("E_PATCH_STALE_BASE")).unwrap().clone();
    assert_eq!(d["fixes"][0]["replacement"], json!(format!("#{}", after["ir_hash"].as_str().unwrap())));

    // A probation trap rolls back: exit 4, rolled_back true, generation and state unchanged.
    let inspect = t.json(&["inspect", "counter"], 0)["result"].clone();
    let overflow = t.write("ovf.zorn", &template(&std::fs::read_to_string(fixture("patch_overflow.zorn")).unwrap(), &inspect));
    let v = t.json(&["patch", "counter", overflow.to_str().unwrap()], 4);
    assert_eq!(error_code(&v), "E_PROBATION_TRAP", "{v}");
    assert_eq!(v["error"]["details"]["rolled_back"], json!(true));
    assert_eq!(t.json(&["inspect", "counter", "--brief"], 0)["result"]["generation"], json!(2));
    assert_eq!(t.json(&["state", "counter"], 0)["result"]["value"], state);

    // history, rollback in both modes.
    let v = t.json(&["history", "counter"], 0);
    assert!(v["result"]["entries"].as_array().unwrap().len() >= 3, "{v}");
    assert_eq!(error_code(&t.json(&["rollback", "counter"], 4)), "E_ROLLBACK_NEEDS_MIGRATION");
    let run = t.run(&["rollback", "counter", "--mode", "snapshot"]);
    assert_eq!(run.code, Some(2), "snapshot mode without --json requires --yes: {}", run.stderr);
    assert!(run.stderr.contains("discards"), "{}", run.stderr);
    let v = t.json(&["rollback", "counter", "--mode", "snapshot"], 0);
    assert_eq!(v["result"]["mode"], json!("snapshot"));
    // The snapshot taken before the v2 commit (count0), then one probation tick of the old code.
    assert_eq!(t.json(&["state", "counter"], 0)["result"]["value"], json!({"count": count0 + 1, "step_size": 1}));

    let v = t.json(&["stop", id], 0);
    assert_eq!(v["result"]["stopped"], json!(true));
    assert_eq!(error_code(&t.json(&["inspect", id], 3)), "E_TARGET_NOT_FOUND");
    assert_eq!(error_code(&t.json(&["source", id], 3)), "E_TARGET_NOT_FOUND");
    t.assert_clean();
}

/// A proxy in front of a real host that applies another patch just before it forwards the CLI's
/// `patch` request, so the host's own gate sees a stale base.
fn racing_proxy(t: &Tmp, real_socket: PathBuf, inspect: &Value) -> PathBuf {
    let racer = t.write("racer.zorn", &template(&std::fs::read_to_string(fixture("patch_step3.zorn")).unwrap(), inspect));
    let initial_hash = inspect["ir_hash"].clone();
    let socket = t.path("proxy.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let rt = t.rt();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(conn) = conn else { return };
            let mut writer = conn.try_clone().unwrap();
            let upstream = std::os::unix::net::UnixStream::connect(&real_socket).unwrap();
            let mut up_writer = upstream.try_clone().unwrap();
            let mut up_reader = BufReader::new(upstream);
            for line in BufReader::new(conn).lines() {
                let Ok(line) = line else { break };
                let request: Value = serde_json::from_str(&line).unwrap();
                if request["method"] == "patch" {
                    assert_eq!(request["params"]["base_ir_hash"], initial_hash);
                    let out = Command::new(BIN).args(["--json", "patch"]).arg(&real_socket).arg(&racer)
                        .env("ZORN_RUNTIME_DIR", &rt).output().unwrap();
                    assert_eq!(out.status.code(), Some(0), "racing patch: {}", String::from_utf8_lossy(&out.stdout));
                }
                writeln!(up_writer, "{line}").unwrap();
                let mut reply = String::new();
                up_reader.read_line(&mut reply).unwrap();
                writer.write_all(reply.as_bytes()).unwrap();
            }
        }
    });
    socket
}

#[test]
fn live_gate_refusal_after_a_concurrent_patch() {
    let t = Tmp::new("gate");
    let Some(started) = start(&t, "counter.zorn", &["--paused"]) else { return skip_note() };
    let inspect = t.json(&["inspect", "counter"], 0)["result"].clone();
    let ours = t.write("ours.zorn", &template(&std::fs::read_to_string(fixture("patch_v2.zorn")).unwrap(), &inspect));
    let proxy = racing_proxy(&t, PathBuf::from(started["socket"].as_str().unwrap()), &inspect);
    let v = t.json(&["patch", proxy.to_str().unwrap(), ours.to_str().unwrap()], 4);
    assert_eq!(error_code(&v), "E_PATCH_STALE_BASE", "{v}");
    assert_eq!(v["error"]["details"]["rolled_back"], json!(false));
    // Only the racing patch was applied.
    assert_eq!(t.json(&["inspect", "counter", "--brief"], 0)["result"]["generation"], json!(2));
    t.json(&["stop", "counter"], 0);
    t.assert_clean();
}

#[test]
fn live_apply_assume_current_refuses_a_concurrent_patch() {
    let t = Tmp::new("apply-race");
    let Some(started) = start(&t, "counter.zorn", &["--paused"]) else { return skip_note() };
    let inspect = t.json(&["inspect", "counter"], 0);
    let source = std::fs::read_to_string(fixture("counter.zorn")).unwrap();
    t.write("edited.zorn", &source.replace("s.count + s.step_size", "s.count + 2 * s.step_size"));
    let proxy = racing_proxy(&t, PathBuf::from(started["socket"].as_str().unwrap()), &inspect["result"]);
    let v = t.json(&["apply", proxy.to_str().unwrap(), "edited.zorn", "--assume-current"], 4);
    assert_eq!(error_code(&v), "E_PATCH_STALE_BASE", "{v}");
    assert_eq!(v["error"]["details"]["rolled_back"], false);
    assert_eq!(t.json(&["inspect", "counter", "--brief"], 0)["result"]["generation"], 2);
    t.json(&["stop", "counter"], 0);
    t.assert_clean();
}

#[test]
fn live_json_stdout_stays_clean_with_cell_logging() {
    let t = Tmp::new("log");
    if start(&t, "counter.zorn", &[]).is_none() { return skip_note(); }
    t.json(&["stop", "counter"], 0);
    // Foreground: the host's log passes through on stderr; stdout carries only the envelope.
    let run = t.run(&["--json", "run", fixture("logger.zorn").to_str().unwrap(), "--max-ticks", "3", "--tick-ms", "1"]);
    let v = run.envelope("run");
    assert_eq!(run.code, Some(0), "{v}\n{}", run.stderr);
    assert_eq!(v["result"]["exit_status"], json!(0));
    assert!(run.stderr.contains("tick from the logger cell"), "{}", run.stderr);
    // Detached: the log goes to the launch log, reported in the result.
    let started = start(&t, "logger.zorn", &["--tick-ms", "1"]).unwrap();
    let log = PathBuf::from(started["log"].as_str().unwrap());
    let deadline = Instant::now() + Duration::from_secs(10);
    while !std::fs::read_to_string(&log).unwrap_or_default().contains("tick from the logger cell") && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(std::fs::read_to_string(&log).unwrap().contains("tick from the logger cell"));
    t.json(&["stop", "logger"], 0);
    t.json(&["list"], 0);
    assert!(!log.exists(), "list removes the launch log of a stopped process");
    t.assert_clean();
}

// ---- E2E runner ------------------------------------------------------------------------------

fn e2e(t: &Tmp, suites: &Path) -> Run {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let out = Command::new("sh").arg(root.join("tests/e2e/run.sh")).env("E2E_SUITES_DIR", suites).env("ZORN", BIN)
        .env("TMPDIR", &t.dir).stdin(Stdio::null()).output().unwrap();
    Run { code: out.status.code(), stdout: String::from_utf8_lossy(&out.stdout).into(), stderr: String::from_utf8_lossy(&out.stderr).into() }
}

#[test]
fn e2e_runner_with_zero_trivial_and_failing_suites() {
    let t = Tmp::new("e2e");
    let empty = t.path("none");
    std::fs::create_dir(&empty).unwrap();
    let run = e2e(&t, &empty);
    assert_eq!(run.code, Some(0), "{}{}", run.stdout, run.stderr);
    assert!(run.stdout.contains("0 passed, 0 failed"), "{}", run.stdout);

    // The self-test suite starts and stops the counter through lib/common.sh (skipped while the
    // host profile is not admitted).
    let selftest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/e2e/lib/selftest");
    let run = e2e(&t, &selftest);
    assert_eq!(run.code, Some(0), "{}{}", run.stdout, run.stderr);
    assert!(run.stdout.contains("PASS counter") || run.stdout.contains("SKIP counter"), "{}", run.stdout);

    let failing = t.path("failing");
    std::fs::create_dir_all(failing.join("a-ok")).unwrap();
    std::fs::create_dir_all(failing.join("b-broken")).unwrap();
    std::fs::write(failing.join("a-ok/run.sh"), ". \"$E2E_LIB/common.sh\"\ne2e_init\nzr explain E_CELL_BUSY\nassert_exit 0\n").unwrap();
    std::fs::write(failing.join("b-broken/run.sh"), ". \"$E2E_LIB/common.sh\"\ne2e_init\nzr check missing.zorn\nassert_exit 0\n").unwrap();
    let run = e2e(&t, &failing);
    assert_eq!(run.code, Some(1), "{}{}", run.stdout, run.stderr);
    let lines: Vec<&str> = run.stdout.lines().filter(|l| l.starts_with("PASS") || l.starts_with("FAIL")).collect();
    assert_eq!(lines, ["PASS a-ok", "FAIL b-broken (exit 1)"], "{}", run.stdout);
    // The suites' temporary directories are removed by the exit trap.
    let left: Vec<_> = std::fs::read_dir(&t.dir).unwrap().filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with("zorn-e2e.")).collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn live_foreground_run_stops_cleanly_on_ctrl_c() {
    let t = Tmp::new("ctrlc");
    if start(&t, "counter.zorn", &[]).is_none() { return skip_note(); }
    t.json(&["stop", "counter"], 0);
    // A terminal's Ctrl-C reaches the whole foreground process group: the CLI and the host.
    let child = Command::new(BIN).args(["--json", "run"]).arg(fixture("counter.zorn"))
        .env("ZORN_RUNTIME_DIR", t.rt()).current_dir(&t.dir).stdin(Stdio::null())
        .stdout(Stdio::piped()).stderr(Stdio::piped())
        .process_group(0).spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while t.sidecar_pids().is_empty() && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(10)); }
    assert!(!t.sidecar_pids().is_empty(), "the host did not start");
    // SAFETY: signals the process group this test just created.
    unsafe { libc::kill(-(child.id() as i32), libc::SIGINT); }
    let out = child.wait_with_output().unwrap();
    let run = Run { code: out.status.code(), stdout: String::from_utf8_lossy(&out.stdout).into(), stderr: String::from_utf8_lossy(&out.stderr).into() };
    let v = run.envelope("run");
    assert_eq!(run.code, Some(0), "{v}\n{}", run.stderr);
    assert_eq!(v["result"]["exit_status"], json!(0));
    t.assert_clean();
}
