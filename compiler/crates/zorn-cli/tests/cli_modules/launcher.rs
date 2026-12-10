use std::os::unix::fs::FileTypeExt;

use super::*;

#[test]
fn live_run_bundle_without_recompiling() {
    let t = Tmp::new("bundle-run");
    let bundle = t.path("counter.zornbundle");
    let bundle = bundle.to_str().unwrap();
    let built = t.json(&["build", fixture("counter.zorn").to_str().unwrap(), "-o", bundle], 0);
    // A source build cannot succeed with this compiler, but the existing bundle can run.
    let no_cc = t.path("no-compiler");
    let run = t.run_env(&["--json", "run", bundle, "--paused", "--detach"], &[("CC", no_cc.to_str().unwrap())]);
    let v = run.envelope("run");
    if error_code(&v) == "E_TARGET_UNSUPPORTED" {
        assert_eq!(run.code, Some(4), "{v}\nstderr: {}", run.stderr);
        return skip_note();
    }
    assert_eq!(run.code, Some(0), "{v}\nstderr: {}", run.stderr);
    assert_eq!(v["result"]["ir_hash"], built["result"]["ir_hash"]);
    t.json(&["tick", "counter", "3"], 0);
    assert_eq!(t.json(&["state", "counter", "--path", "count"], 0)["result"]["value"], json!(3));
    t.json(&["stop", "counter"], 0);
}

#[test]
fn live_native_bindings_survive_zorn_edits_without_reloading_c() {
    let t = Tmp::new("live-native");
    t.write("math.c", include_str!("../../../../../examples/native-math/math.c"));
    t.write("math.zornproj", include_str!("../../../../../examples/native-math/math.zornproj"));
    let source = r#"extern "C" fn twice(x: i32) caps [native] -> i32;
        struct S { n: i32 }
        cell counter { state: S; caps: [native]; }
        fn counter.init() -> S { return S { n: 1 }; }
        fn counter.step(inout s: S, dt: f64) caps [native] -> void { s.n = twice(s.n); }
    "#;
    t.write("main.zorn", source);
    let refused = t.run(&["--json", "run", "math.zornproj", "--allow-native", "--store", "native-store", "--max-ticks", "1"]);
    assert_eq!(error_code(&refused.envelope("run")), "E_USAGE");
    assert!(!t.path("native-store").exists());
    let started = t.json(&["run", "math.zornproj", "--allow-native", "--detach", "--paused"], 0);
    let socket = started["result"]["socket"].as_str().unwrap();
    t.json(&["tick", socket, "1"], 0);
    let base = t.json(&["source", socket], 0);
    t.write("main.zorn", &source.replace("twice(s.n);", "twice(s.n) + 1;"));
    t.write("math.c", "#error live edits must not recompile C\n");
    t.json(&["apply", socket, "math.zornproj", "--base", base["result"]["ir_hash"].as_str().unwrap(), "--probation-ticks", "0"], 0);
    t.json(&["tick", socket, "1"], 0);
    assert_eq!(t.json(&["state", socket, "--path", "n"], 0)["result"]["value"], 5);
    t.json(&["stop", socket], 0);
}

#[test]
fn run_once_artifacts_refuse_flags_before_running() {
    let t = Tmp::new("once-artifacts");
    let source = t.write("once.zorn", "println(\"ran\");\n");
    let bundle = t.path("once.zornbundle");
    let built = t.json(&["build", source.to_str().unwrap(), "-o", bundle.to_str().unwrap()], 0);
    let binary = built["result"]["binary"].as_str().unwrap();
    for path in [bundle.to_str().unwrap(), binary] {
        for flag in ["--detach", "--paused", "--store", "--restore"] {
            let store = t.path("forbidden-store");
            let args = match flag {
                "--store" => vec!["--json", "run", path, "--store", store.to_str().unwrap()],
                "--restore" => vec!["--json", "run", path, "--store", store.to_str().unwrap(), "--restore"],
                _ => vec!["--json", "run", path, flag],
            };
            let run = t.run(&args);
            let v = run.envelope("run");
            assert_eq!(run.code, Some(2), "{path} {flag}: {v}\nstderr: {}", run.stderr);
            assert_eq!(error_code(&v), "E_USAGE", "{path} {flag}: {v}");
            assert!(!run.stderr.lines().any(|line| line == "ran"), "{path} {flag}: {}", run.stderr);
            assert!(!store.exists(), "run-once launch created a store");
            t.assert_clean();
        }
    }
}

#[test]
fn run_once_bundle_and_binary_wait_for_program_completion() {
    let t = Tmp::new("once-wait");
    let source = t.write("wait.zorn", r#"extern "C" fn zorn_stdin_read(inout buffer: Bytes, start: usize, count: usize) caps [stdin] -> i64;
let mut buffer = bytes_new();
bytes_push(inout buffer, 0);
assert zorn_stdin_read(inout buffer, 0, 1) == 1;
println("released");
"#);
    let bundle = t.path("wait.zornbundle");
    let built = t.json(&["build", source.to_str().unwrap(), "-o", bundle.to_str().unwrap()], 0);
    let binary = built["result"]["binary"].as_str().unwrap();
    for path in [bundle.to_str().unwrap(), binary] {
        let mut child = Command::new(BIN).args(["--json", "run", path])
            .env("ZORN_RUNTIME_DIR", t.rt()).current_dir(&t.dir)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert!(child.try_wait().unwrap().is_none(), "{path} exited before input arrived");
        child.stdin.take().unwrap().write_all(b"x").unwrap();
        let output = child.wait_with_output().unwrap();
        let run = Run { code: output.status.code(), stdout: String::from_utf8_lossy(&output.stdout).into(),
            stderr: String::from_utf8_lossy(&output.stderr).into() };
        let v = run.envelope("run");
        assert_eq!(run.code, Some(0), "{path}: {v}\nstderr: {}", run.stderr);
        assert_eq!(v["result"]["run_once"], true);
        assert_eq!(run.stderr, "released\n");
        t.assert_clean();
    }
}

#[test]
fn live_run_uses_runtime_env_and_explicit_socket_dir() {
    let env = Tmp::new("env-rt");
    let explicit = Tmp::new("flag-rt");
    let env_dir = env.rt();
    let explicit_dir = explicit.rt();
    let flag = explicit_dir.to_str().unwrap();
    let Some(from_env) = start(&env, "counter.zorn", &["--paused"]) else { return skip_note() };
    let from_flag = start(&env, "counter.zorn", &["--paused", "--socket-dir", flag]).expect("the same host already started");

    for (dir, started, list) in [
        (&env_dir, from_env, env.json(&["list"], 0)),
        (&explicit_dir, from_flag, env.json(&["list", "--socket-dir", flag], 0)),
    ] {
        let id = started["id"].as_str().unwrap();
        let socket = dir.join(format!("{id}.sock"));
        let path = dir.join(format!("{id}.json"));
        assert_eq!(started["socket"], json!(socket));
        assert!(std::fs::metadata(&socket).unwrap().file_type().is_socket(), "{socket:?}");
        let sidecar: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(sidecar["pid"], started["pid"], "{sidecar}");
        assert_eq!(sidecar["socket"], json!(socket), "{sidecar}");
        let listed = list["result"]["processes"].as_array().unwrap();
        assert_eq!(listed.len(), 1, "{list}");
        assert_eq!(listed[0]["id"], json!(id), "{list}");
        assert_eq!(listed[0]["sidecar"], json!(path), "{list}");
    }
    env.json(&["stop", "counter"], 0);
    env.json(&["stop", "counter", "--socket-dir", flag], 0);
}

#[test]
fn live_run_measured_dt_reaches_the_cell() {
    let t = Tmp::new("measured");
    let Some(_) = start(&t, "launch_flags.zorn", &["--paused", "--tick-ms", "10", "--dt", "measured"])
        else { return skip_note() };
    // DESIGN §7.2: a manual tick uses nominal dt and does not consume the first scheduled
    // step, which also uses nominal dt even though the manual tick started long before it.
    t.json(&["tick", "flags"], 0);
    std::thread::sleep(Duration::from_millis(125));
    t.json(&["resume", "flags"], 0);
    let poll = |path: &str, done: &dyn Fn(f64) -> bool, what: &str| {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let v = t.json(&["state", "flags", "--path", path], 0);
            let dt = v["result"]["value"].as_f64().unwrap();
            if done(dt) { break dt; }
            assert!(Instant::now() < deadline, "{what}: {v}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let first = poll("second_dt", &|dt| dt != 0.0, "the resumed cell didn't record dt");
    assert_eq!(first, 0.01, "expected the nominal dt (0.01 s) for the first scheduled step");
    // Later scheduled steps see the measured interval since the previous step started. A pause
    // longer than 10 × nominal makes the next interval clamp to 100 ms; waiting for commands can
    // only make it longer. The clamp also bounds every other step, so the maximum is exactly it.
    t.json(&["pause", "flags"], 0);
    std::thread::sleep(Duration::from_millis(125));
    t.json(&["resume", "flags"], 0);
    poll("max_dt", &|dt| (dt - 0.1).abs() < 1e-12, "expected a clamped measured dt (0.1 s)");
    t.json(&["stop", "flags"], 0);
}

#[test]
fn live_configure_retimes_the_scheduler_and_preserves_the_cell() {
    let t = Tmp::new("configure");
    let Some(started) = start(&t, "launch_flags.zorn", &["--paused", "--tick-ms", "10", "--dt", "measured"])
        else { return skip_note() };
    let before = t.json(&["inspect", "flags"], 0)["result"].clone();
    assert_eq!((&before["status"], &before["timing"]["tick_ms"]), (&json!("paused"), &json!(10)), "{before}");
    let state = t.json(&["state", "flags"], 0)["result"].clone();

    let v = t.json(&["configure", "flags", "--tick-ms", "40"], 0);
    assert_eq!(v["result"], json!({"tick_ms": 40}), "{v}");
    // Re-arming the period changes none of the process, generation, state or paused status.
    let after = t.json(&["inspect", "flags"], 0)["result"].clone();
    for field in ["cell_name", "generation", "tick", "ir_hash", "state_type_hash", "status"] {
        assert_eq!(after[field], before[field], "configure changed {field}: {after}");
    }
    assert_eq!(after["timing"]["tick_ms"], json!(40), "{after}");
    assert_eq!(t.json(&["state", "flags"], 0)["result"], state);
    let pid = started["pid"].clone();
    let listed = t.json(&["list"], 0)["result"]["processes"].clone();
    assert!(listed.as_array().unwrap().iter().any(|p| p["pid"] == pid), "the same process {pid} is still running: {listed}");
    // Setting the same value is a no-op.
    assert_eq!(t.json(&["configure", "flags", "--tick-ms", "40"], 0)["result"], json!({"tick_ms": 40}));

    // The fixture records its second invocation. Consume the first with a paused tick.
    t.json(&["tick", "flags"], 0);
    assert_eq!(t.json(&["state", "flags", "--path", "max_dt"], 0)["result"]["value"], json!(0.04));
    // The first scheduled step after resume uses the new nominal dt (DESIGN §7.2): the
    // re-armed scheduler runs the cell, and 0.04 s is the period configure installed.
    t.json(&["resume", "flags"], 0);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let v = t.json(&["state", "flags", "--path", "second_dt"], 0);
        let dt = v["result"]["value"].as_f64().unwrap();
        if dt != 0.0 {
            assert_eq!(dt, 0.04, "expected the configured nominal dt: {v}");
            break;
        }
        assert!(Instant::now() < deadline, "the configured scheduler did not step: {v}");
        std::thread::sleep(Duration::from_millis(10));
    }
    // While running, re-arming takes effect from the change: a 5 s period stops the scheduler,
    // and 20 ms starts it again without a restart.
    let steps = || t.json(&["state", "flags", "--path", "steps"], 0)["result"]["value"].as_u64().unwrap();
    t.json(&["configure", "flags", "--tick-ms", "5000"], 0);
    let stopped = steps();
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(steps(), stopped, "the scheduler kept the previous period");
    t.json(&["configure", "flags", "--tick-ms", "20"], 0);
    let deadline = Instant::now() + Duration::from_secs(5);
    while steps() == stopped {
        assert!(Instant::now() < deadline, "the re-armed scheduler did not resume");
        std::thread::sleep(Duration::from_millis(10));
    }
    t.json(&["stop", "flags"], 0);
}

#[test]
fn live_run_mem_limit_traps_an_arena_allocation() {
    for (tag, flags, expected_len) in [
        ("unlimited", &["--paused"][..], 1),
        // The empty arena's state fits, but its first allocation does not.
        ("limited", &["--paused", "--mem-limit", "64"][..], 0),
    ] {
        let t = Tmp::new(tag);
        let Some(_) = start(&t, "launch_flags.zorn", flags) else { return skip_note() };
        if expected_len == 0 {
            let v = t.json(&["tick", "flags"], 4);
            assert_eq!(error_code(&v), "E_STEP_TRAP", "{v}");
            assert_eq!(v["error"]["details"]["fault"]["trap"], json!("TRAP_OOM"), "{v}");
            let v = t.json(&["inspect", "flags", "--brief"], 0);
            assert_eq!(v["result"]["status"], json!("parked"), "{v}");
        } else {
            t.json(&["tick", "flags"], 0);
        }
        let v = t.json(&["state", "flags", "--path", "values"], 0);
        assert_eq!(v["result"]["value"]["len"], json!(expected_len), "{v}");
        t.json(&["stop", "flags"], 0);
    }
}
