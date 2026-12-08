//! Differential execution of every runnable conformance fixture with GCC and Clang.
//! Invoked explicitly by `make test-diff-cc`; the regular conformance tests retain
//! their independent, annotation-based oracle and real watchdog deadlines.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use common::*;
use serde_json::Value;

#[derive(Debug)]
struct Case {
    ticks: u64,
    deadline_ms: Option<u64>,
    state: Option<Value>,
    trap: Option<(String, String)>,
    status: Option<String>,
}

fn case(path: &Path) -> Case {
    let source = std::fs::read_to_string(path).unwrap();
    let mut result = Case { ticks: 1, deadline_ms: None, state: None, trap: None, status: None };
    for line in source.lines() {
        let Some((key, value)) = line.strip_prefix("//! ").and_then(|s| s.split_once(": ")) else { continue };
        match key {
            "ticks" => result.ticks = value.parse().unwrap(),
            "step-deadline-ms" => result.deadline_ms = Some(value.parse().unwrap()),
            "expect-state" => result.state = Some(serde_json::from_str(value).unwrap()),
            "expect-status" => result.status = Some(value.into()),
            "expect-trap" => {
                let (code, function) = value.split_once(" in ").unwrap();
                result.trap = Some((code.into(), function.into()));
            }
            _ => {}
        }
    }
    result
}

#[derive(Debug, PartialEq)]
struct Observation {
    result: Value,
    report: String,
    output: Vec<u8>,
    stderr: Vec<u8>,
}

fn execute(binary: &Path, args: &[String], sanitize: bool) -> Result<Observation, String> {
    let report = binary.parent().expect("bundle parent").join("diff-report.json");
    let mut command = Command::new("timeout");
    command.arg("60s").arg(mini_host(sanitize)).arg(binary).args(args).arg("--report-file").arg(&report);
    if sanitize {
        command.env("ASAN_OPTIONS", "detect_leaks=1:abort_on_error=1");
        command.env("UBSAN_OPTIONS", "halt_on_error=1:print_stacktrace=1");
    }
    let output = command.output().map_err(|e| format!("cannot run mini host: {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() || stderr.contains("AddressSanitizer") || stderr.contains("LeakSanitizer")
        || stderr.contains("runtime error:")
    {
        return Err(format!("mini host exited {}\nstdout: {stdout}\nstderr: {stderr}", output.status));
    }
    let report_bytes = std::fs::read(&report)
        .map_err(|e| format!("cannot read mini host report: {e}\nstdout: {stdout}\nstderr: {stderr}"))?;
    let report = String::from_utf8(report_bytes)
        .map_err(|e| format!("non-UTF-8 mini host report: {e}\nstdout: {stdout}\nstderr: {stderr}"))?;
    let result: Value = serde_json::from_str(&report)
        .map_err(|e| format!("invalid mini host report: {e}\nstdout: {stdout}\nstderr: {stderr}"))?;
    Ok(Observation { result, report, output: output.stdout, stderr: output.stderr })
}

fn check_expected(observed: &Observation, case: &Case) -> Result<(), String> {
    let result = &observed.result;
    if result["state_valid"] != true { return Err(format!("invalid reflected state: {result}")); }
    if let Some(expected) = &case.state && !subset(expected, &result["state"]) {
        return Err(format!("expected state {expected}, got {}", result["state"]));
    }
    let expected_status = case.status.as_deref().unwrap_or("running");
    if result["status"] != expected_status { return Err(format!("expected status {expected_status}: {result}")); }
    match &case.trap {
        Some((code, function)) if result["trap"]["code"] == code.as_str() && result["trap"]["fn"] == function.as_str() => {}
        Some((code, function)) => return Err(format!("expected {code} in {function}: {result}")),
        None if !result["trap"].is_null() => return Err(format!("unexpected trap: {result}")),
        None => {}
    }
    if case.trap.is_none() && result["ticks"] != case.ticks { return Err(format!("expected {} ticks: {result}", case.ticks)); }
    if case.trap.is_some() && !result["ticks"].as_u64().is_some_and(|n| n < case.ticks) {
        return Err(format!("trap did not stop the requested {} ticks: {result}", case.ticks));
    }
    Ok(())
}

fn run_case(path: &Path, sanitizer_script: &Path, expected_output: Option<(&[u8], &[u8])>) -> Result<(), String> {
    let name = path.file_stem().unwrap().to_string_lossy();
    let source = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let spec = case(path);
    let ir = program(&source);
    let dir = TempDir::new(&name);
    let mut args = vec!["--ticks".into(), spec.ticks.to_string()];
    if spec.trap.as_ref().is_some_and(|(code, _)| code == "TRAP_DEADLINE") {
        // A wall-clock deadline is intentionally nondeterministic. Both cells instead
        // receive the same deadline on poll 8, after entry into the fixture's loop or recursion.
        args.extend(["--deadline-safepoints".into(), "8".into()]);
    } else if let Some(ms) = spec.deadline_ms {
        args.extend(["--deadline-ms".into(), ms.to_string()]);
    }
    for sanitize in [false, true] {
        let mode = if sanitize { "ASan+UBSan" } else { "-O2" };
        let mut observations = Vec::new();
        for cc in ["gcc", "clang"] {
            let flag = format!("-Wl,--version-script={}", sanitizer_script.display());
            let mut extra = if sanitize { SANITIZE.to_vec() } else { Vec::new() };
            if sanitize { extra.push(&flag); }
            let bundle_dir = dir.path().join(format!("{cc}-{mode}"));
            let bundle = build(&ir, &bundle_dir, cc, if sanitize { "-O1" } else { "-O2" }, &extra)
                .map_err(|e| format!("{name} [{cc} {mode}] build failed: {e}\n{}", e.details))?;
            if bundle.profile.family != cc {
                return Err(format!("{name} [{cc} {mode}]: {cc} identifies as {}", bundle.profile.family));
            }
            let observed = execute(&bundle.binary, &args, sanitize)
                .map_err(|e| format!("{name} [{cc} {mode}]: {e}"))?;
            check_expected(&observed, &spec).map_err(|e| format!("{name} [{cc} {mode}]: {e}"))?;
            if let Some((stdout, stderr)) = expected_output && (observed.output != stdout || observed.stderr != stderr) {
                return Err(format!("{name} [{cc} {mode}]: unexpected output: stdout {:?}, stderr {:?}",
                                   observed.output, observed.stderr));
            }
            observations.push(observed);
        }
        if observations[0] != observations[1] {
            let describe = |label: &str, observed: &Observation| format!(
                "{label} report: {}\n{label} stdout bytes: {:?}\n{label} stderr bytes: {:?}",
                observed.report.trim_end(), observed.output, observed.stderr,
            );
            return Err(format!("{name} [{mode}]: GCC and Clang observations differ\n{}\n{}",
                               describe("GCC", &observations[0]), describe("Clang", &observations[1])));
        }
    }
    Ok(())
}

fn linker_script(dir: &TempDir) -> PathBuf {
    let path = dir.path().join("exports.map");
    std::fs::write(&path, "{ global: zorn_cell_describe; local: *; };\n").unwrap();
    path
}

#[test]
#[ignore = "run explicitly via make test-diff-cc"]
fn captures_output_and_log_before_a_trap() {
    let scratch = TempDir::new("diff-cc-output");
    let fixture = scratch.path().join("output.zorn");
    std::fs::write(&fixture, r#"//! ticks: 1
//! expect-trap: TRAP_ASSERT in counter.step
//! expect-status: parked
//! expect-state: {"value":41}
extern "C" fn zorn_log_i64(v: i64) caps [log] -> void;
struct State { value: i64 }
cell counter { state: State; caps: [log, stdout]; }
fn counter.init() -> State { return State { value: 0 }; }
fn counter.step(inout s: State, dt: f64) caps [log, stdout] -> void {
    println("before");
    zorn_log_i64(17);
    s.value = 41;
    assert false;
}
"#).unwrap();
    run_case(&fixture, &linker_script(&scratch), Some((b"before\n", b"17\n"))).unwrap();
}

#[test]
#[ignore = "run explicitly via make test-diff-cc"]
fn full_corpus() {
    assert!(have("gcc") && have("clang"), "both gcc and clang are required");
    let root = repo().join("tests/conformance/run");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(root).unwrap().map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "zorn")).collect();
    paths.sort();
    assert!(!paths.is_empty(), "no runnable conformance fixtures found");
    // Clang's ASan adds metadata globals; hide these with a test-only linker script
    // without disabling global instrumentation or weakening the bundle export check.
    let scratch = TempDir::new("diff-cc-script");
    let script = linker_script(&scratch);
    mini_host(false);
    mini_host(true);
    let count = paths.len();
    let queue = Mutex::new(paths);
    let failures = Mutex::new(Vec::new());
    let jobs = std::env::var("DIFF_CC_JOBS").map_or_else(
        |_| std::thread::available_parallelism().map_or(4, |n| n.get()).min(4),
        |v| v.parse::<usize>().expect("DIFF_CC_JOBS must be a positive integer"),
    );
    assert!(jobs > 0, "DIFF_CC_JOBS must be positive");
    std::thread::scope(|scope| {
        for _ in 0..jobs {
            let script = &script;
            scope.spawn(|| loop {
                let Some(path) = queue.lock().unwrap().pop() else { break };
                if let Err(failure) = run_case(&path, script, None) { failures.lock().unwrap().push(failure); }
            });
        }
    });
    let mut failures = failures.into_inner().unwrap();
    failures.sort();
    assert!(failures.is_empty(), "{} of {count} fixtures failed:\n{}", failures.len(), failures.join("\n\n"));
    eprintln!("differential conformance: {count} fixtures matched with GCC and Clang, plain and ASan+UBSan");
}
