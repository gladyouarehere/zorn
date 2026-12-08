//! Every case of `tests/conformance/run` reaches its annotated state or trap (ticket tk-b077e4),
//! built with each available compiler at -O2 and run by the mini host.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use common::*;
use serde_json::Value;

#[derive(Debug, Default)]
struct Case {
    ticks: u64,
    deadline_ms: Option<u64>,
    state: Option<Value>,
    trap: Option<(String, String)>,
    status: Option<String>,
    unspecified: bool,
}

fn parse_case(text: &str) -> Case {
    let mut case = Case { ticks: 1, ..Case::default() };
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("//!") else { continue };
        let (key, value) = rest.split_once(':').map(|(k, v)| (k.trim(), v.trim())).unwrap_or((rest.trim(), ""));
        match key {
            "ticks" => case.ticks = value.parse().unwrap(),
            "step-deadline-ms" => case.deadline_ms = Some(value.parse().unwrap()),
            "expect-state" => case.state = Some(serde_json::from_str(value).unwrap()),
            "expect-status" => case.status = Some(value.into()),
            "expect-trap" => {
                let (code, func) = value.split_once(" in ").unwrap();
                case.trap = Some((code.trim().into(), func.trim().into()));
            }
            "expect" if value.starts_with("UNSPECIFIED") => case.unspecified = true,
            _ => {}
        }
    }
    case
}

fn cases() -> Vec<PathBuf> {
    let dir = repo().join("tests/conformance/run");
    let mut v: Vec<_> = std::fs::read_dir(dir).unwrap().filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "zorn")).collect();
    v.sort();
    v
}

/// Runs one case and returns a failure description, or `None` when it passes.
fn run_case(path: &Path, cc: &str, opt: &str, sanitize: bool) -> Option<String> {
    let name = path.file_stem().unwrap().to_string_lossy().to_string();
    let text = std::fs::read_to_string(path).unwrap();
    let case = parse_case(&text);
    let ir = program(&text);
    let dir = TempDir::new(&name);
    let extra: &[&str] = if sanitize { SANITIZE } else { &[] };
    let report = match build(&ir, dir.path(), cc, opt, extra) {
        Ok(r) => r,
        Err(e) => return Some(format!("{name} [{cc} {opt}]: build failed: {e}\n{}", e.details)),
    };
    let mut args = vec!["--ticks".to_string(), case.ticks.to_string()];
    if let Some(ms) = case.deadline_ms { args.extend(["--deadline-ms".into(), ms.to_string()]); }
    let run = run_cell(&report.binary, sanitize, &args);
    let fail = |why: String| Some(format!("{name} [{cc} {opt}{}]: {why}\nresult: {}\nstderr: {}", if sanitize { " asan" } else { "" }, run.json, run.stderr));
    if run.code != Some(0) { return fail(format!("mini_host exited with {:?}", run.code)); }
    if case.unspecified { return None; }
    if let Some(status) = &case.status && run.json["status"] != status.as_str() {
        return fail(format!("expected status {status}"));
    }
    match &case.trap {
        Some((code, func)) => {
            if run.json["trap"]["code"] != code.as_str() || run.json["trap"]["fn"] != func.as_str() {
                return fail(format!("expected {code} in {func}"));
            }
        }
        None if !run.json["trap"].is_null() => return fail("unexpected trap".into()),
        None => {}
    }
    if case.status.is_none() && run.json["status"] != "running" { return fail("expected status running".into()); }
    if let Some(state) = &case.state && !subset(state, &run.json["state"]) {
        return fail(format!("expected state {state}"));
    }
    None
}

/// Runs every case with `jobs` threads.
fn run_all(cc: &str, opt: &str, sanitize: bool) {
    let all = cases();
    assert!(all.len() >= 80, "conformance corpus not found");
    mini_host(sanitize);
    let queue = Mutex::new(all.clone());
    let failures = Mutex::new(Vec::new());
    let jobs = std::thread::available_parallelism().map_or(4, |n| n.get()).min(16);
    std::thread::scope(|s| {
        for _ in 0..jobs {
            s.spawn(|| loop {
                let Some(path) = queue.lock().unwrap().pop() else { break };
                if let Some(f) = run_case(&path, cc, opt, sanitize) { failures.lock().unwrap().push(f); }
            });
        }
    });
    let mut failures = failures.into_inner().unwrap();
    failures.sort();
    assert!(failures.is_empty(), "{} of {} cases failed:\n{}", failures.len(), all.len(), failures.join("\n\n"));
}

#[test]
fn numeric_expectations_compare_without_rounding_integers() {
    use serde_json::json;

    let exact = json!(9_007_199_254_740_992u64);
    let next = json!(9_007_199_254_740_993u64);
    let float = json!(9_007_199_254_740_992.0);
    assert!(!subset(&next, &float));
    assert!(!subset(&float, &next));
    assert!(subset(&float, &exact));
    assert!(subset(&exact, &float));
    assert!(!subset(&json!(-1), &json!(-1.5)));
    assert!(subset(&json!(i64::MIN), &json!(i64::MIN as f64)));
    assert!(subset(&json!(u64::MAX), &json!(u64::MAX)));
    assert!(!subset(&json!(u64::MAX), &json!(u64::MAX - 1)));
    assert!(!subset(&json!(u64::MAX), &json!(18_446_744_073_709_551_616.0)));
}

#[test]
fn deadline_grace_distinguishes_delayed_and_missing_polls() {
    let dir = TempDir::new("deadline-grace");
    let root = repo();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/harness/deadline_delay.c");
    for (name, no_poll, code) in [("delayed", false, "TRAP_DEADLINE"), ("missing", true, "TRAP_SIGNAL")] {
        let binary = dir.path().join(format!("{name}.so"));
        let mut cc = std::process::Command::new("cc");
        cc.args(["-std=c17", "-O1", "-Wall", "-Wextra", "-Wpedantic", "-Werror", "-fPIC", "-shared"])
            .arg("-I").arg(root.join("runtime/include"))
            .arg("-I").arg(root.join("runtime/tests/fixtures"));
        if no_poll { cc.arg("-DNO_POLL"); }
        let output = cc.arg(&source).arg("-o").arg(&binary).output().unwrap();
        assert!(output.status.success(), "fixture build failed: {}", String::from_utf8_lossy(&output.stderr));
        let run = run_cell(&binary, false, &["--deadline-ms".into(), "50".into()]);
        assert_eq!(run.code, Some(0), "{}", run.stderr);
        assert_eq!(run.json["status"], "parked", "{}", run.json);
        assert_eq!(run.json["trap"]["phase"], "step", "{}", run.json);
        assert_eq!(run.json["trap"]["code"], code, "{}", run.json);
        assert_eq!(run.json["trap"]["signal"], no_poll, "{}", run.json);
        if !no_poll { assert_eq!(run.json["trap"]["fn"], "counter.step", "{}", run.json); }
    }
}

#[test]
fn run_corpus_gcc() {
    if !have("gcc") { eprintln!("notice: gcc not found; skipped"); return; }
    run_all("gcc", "-O2", false);
}

#[test]
fn run_corpus_clang() {
    if !have("clang") { eprintln!("notice: clang not found; skipped"); return; }
    run_all("clang", "-O2", false);
}

#[test]
fn string_search_clang_o2() {
    if !have("clang") { eprintln!("notice: clang not found; skipped"); return; }
    mini_host(false);
    let path = repo().join("tests/conformance/run/string_join_and_search.zorn");
    if let Some(failure) = run_case(&path, "clang", "-O2", false) { panic!("{failure}"); }
}

#[test]
fn counted_loop_execution() {
    for cc in compilers() {
        for name in [
            "nested_counted_crc", "for_range_boundaries", "for_range_strip_chunks", "loop_control",
            "handles_mutation_during_iteration", "repeat_array_evaluates_once", "deadline_constant_nested_loops",
        ] {
            let path = repo().join(format!("tests/conformance/run/{name}.zorn"));
            if let Some(failure) = run_case(&path, cc, "-O2", false) { panic!("{failure}"); }
        }
    }
}

#[test]
fn run_corpus_gcc_o0() {
    if !have("gcc") { eprintln!("notice: gcc not found; skipped"); return; }
    run_all("gcc", "-O0", false);
}

#[test]
fn run_corpus_clang_o0() {
    if !have("clang") { eprintln!("notice: clang not found; skipped"); return; }
    run_all("clang", "-O0", false);
}

#[test]
fn run_corpus_sanitized() {
    let Some(cc) = compilers().into_iter().next() else { eprintln!("notice: no C compiler; skipped"); return };
    run_all(cc, "-O1", true);
}
