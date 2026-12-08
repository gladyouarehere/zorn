//! Integration tests of the store side of the `zorn` CLI (DESIGN.md §7.8, §8.3): the
//! `--store [DIR]`, `--restore` and `--checkpoint-every` options of `run`, `run <cell-name>`, and
//! the `checkpoint` command.
//!
//! Every invocation runs with `--json` and checks the one-envelope stdout and the exit code. The
//! host command line is checked with a recording fake host; `checkpoint` against an in-process
//! scripted host; and the live cases run against the production host only when it supports the
//! store (otherwise they are skipped with a note).

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_zorn");

fn fixture(name: &str) -> PathBuf { Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name) }

// ---- Harness ------------------------------------------------------------------------------

/// A private directory holding the runtime directory and test files; hosts recorded in its
/// sidecars are killed and the directory removed on drop.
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
        let dir = base.join(format!("alst-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("rt")).unwrap();
        std::fs::set_permissions(dir.join("rt"), std::fs::Permissions::from_mode(0o700)).unwrap();
        Tmp { dir }
    }

    fn rt(&self) -> PathBuf { self.dir.join("rt") }

    fn path(&self, name: &str) -> PathBuf { self.dir.join(name) }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let p = self.path(name);
        std::fs::write(&p, text).unwrap();
        p
    }

    fn run_env(&self, args: &[&str], env: &[(&str, &str)]) -> Run {
        let mut cmd = Command::new(BIN);
        cmd.args(args).env("ZORN_RUNTIME_DIR", self.rt()).current_dir(&self.dir).stdin(Stdio::null());
        for (k, v) in env { cmd.env(k, v); }
        let out = cmd.output().unwrap();
        Run { code: out.status.code(), stdout: String::from_utf8_lossy(&out.stdout).into(), stderr: String::from_utf8_lossy(&out.stderr).into() }
    }

    fn json(&self, args: &[&str], exit: i32) -> Value { self.json_env(args, &[], exit) }

    fn json_env(&self, args: &[&str], env: &[(&str, &str)], exit: i32) -> Value {
        let mut all = vec!["--json"];
        all.extend_from_slice(args);
        let run = self.run_env(&all, env);
        let v = run.envelope(args[0]);
        assert_eq!(run.code, Some(exit), "exit code of {args:?}: {}\nstderr: {}", run.stdout, run.stderr);
        v
    }

    fn sidecar_pids(&self) -> Vec<i32> {
        let Ok(entries) = std::fs::read_dir(self.rt()) else { return Vec::new() };
        entries.filter_map(|e| e.ok()).filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.strip_suffix(".json")?.rsplit_once('-')?.1.parse().ok()
        }).collect()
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
            assert!(v["error"]["code"].is_string() && v["error"]["message"].is_string() && v["error"]["details"].is_object(), "{v}");
        }
        assert_eq!(obj.len(), 4, "envelope has exactly ok, command, result|error, diagnostics: {v}");
        v
    }
}

fn error_code(v: &Value) -> &str { v["error"]["code"].as_str().unwrap_or("") }

fn have_gcc() -> bool { Command::new("gcc").arg("--version").output().is_ok_and(|o| o.status.success()) }

/// A fake `zorn-host` that records its arguments (one per line) and prints a ready line with
/// a `store` member, then exits 0.
fn recording_host(t: &Tmp) -> (PathBuf, PathBuf) {
    let record = t.path("host-argv");
    let script = format!("#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{}'\n\
        printf '{{\"ready\": true, \"pid\": %d, \"cell_name\": \"counter\", \"socket\": \"%s\", \"store\": {{\"dir\": \"/the/store\", \"gen\": 3, \"tick\": 42}}}}\\n' $$ '{}'\n\
        exit 0\n", record.display(), t.rt().join("counter-fake.sock").display());
    let host = t.write("fake-host", &script);
    std::fs::set_permissions(&host, std::fs::Permissions::from_mode(0o755)).unwrap();
    (host, record)
}

fn recorded(record: &Path) -> Vec<String> {
    let mut args: Vec<String> = std::fs::read_to_string(record).unwrap().lines().map(String::from).collect();
    if let Some(i) = args.iter().position(|arg| arg == "--cli-launch") { args.drain(i..=i + 1); }
    args
}

// ---- Usage errors -----------------------------------------------------------------------------

#[test]
fn store_usage_errors_exit_2() {
    let t = Tmp::new("usage");
    let none = [("ZORN_HOST", "/nonexistent/zorn-host")];
    let v = t.json_env(&["run", "counter.zorn", "--restore"], &none, 2);
    assert_eq!(error_code(&v), "E_USAGE");
    assert!(v["error"]["message"].as_str().unwrap().contains("--restore needs --store"), "{v}");
    let v = t.json_env(&["run", "counter.zorn", "--checkpoint-every", "5"], &none, 2);
    assert!(v["error"]["message"].as_str().unwrap().contains("--checkpoint-every needs --store"), "{v}");
    let v = t.json_env(&["run", "counter.zorn", "--store", "--checkpoint-every", "x"], &none, 2);
    assert_eq!(error_code(&v), "E_USAGE");
    assert!(v["error"]["message"].as_str().unwrap().contains("non-negative integer"), "{v}");
    // An invalid cell name is never joined into a path.
    let v = t.json_env(&["run", "../x", "--store"], &none, 2);
    assert_eq!(error_code(&v), "E_USAGE");
    assert!(v["error"]["message"].as_str().unwrap().contains("cell name"), "{v}");
    // `--store` swallowed the only positional.
    let v = t.json_env(&["run", "--store", "mycell"], &none, 2);
    assert_eq!(error_code(&v), "E_USAGE");
    let message = v["error"]["message"].as_str().unwrap();
    assert!(message.contains("--store took \"mycell\" as its directory") && message.contains("--store=DIR"), "{message}");
    // A run usage error lists the store flags.
    assert!(v["error"]["details"]["usage"].as_str().unwrap().contains("--checkpoint-every N"), "{v}");
}

#[test]
fn stored_cell_without_journal_is_not_found() {
    let t = Tmp::new("nojournal");
    std::fs::create_dir_all(t.path("empty")).unwrap();
    let (host, record) = recording_host(&t);
    let v = t.json_env(&["run", "counter", "--store", t.path("empty").to_str().unwrap(), "--detach"],
        &[("ZORN_HOST", host.to_str().unwrap())], 3);
    assert_eq!(error_code(&v), "E_TARGET_NOT_FOUND", "{v}");
    assert!(v["error"]["message"].as_str().unwrap().contains(t.path("empty").to_str().unwrap()), "{v}");
    assert!(!record.exists(), "no host may be started");
    // The default directory is checked the same way.
    let v = t.json_env(&["run", "counter", "--store"], &[("ZORN_HOST", host.to_str().unwrap()),
        ("XDG_STATE_HOME", t.path("state").to_str().unwrap())], 3);
    assert_eq!(error_code(&v), "E_TARGET_NOT_FOUND", "{v}");
    assert_eq!(v["error"]["details"]["store_dir"], json!(t.path("state/zorn/cells/counter")), "{v}");
    assert!(!record.exists(), "no host may be started");
}

// ---- checkpoint against a scripted host -------------------------------------------------------

type Handler = Box<dyn Fn(&str, &Value) -> Option<Value> + Send>;

/// An NDJSON server with a sidecar naming this test process.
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

#[test]
fn checkpoint_reports_the_host_result() {
    let t = Tmp::new("ckpt");
    scripted_host(&t, "stored", Box::new(|method, params| {
        assert_eq!(params, &json!({}));
        match method {
            "checkpoint" => Some(json!({"ok": true, "result": {"path": "/s/checkpoints/7.zornstate", "bytes": 123, "tick": 40}})),
            _ => None,
        }
    }));
    let v = t.json(&["checkpoint", "stored"], 0);
    assert_eq!(v["result"], json!({"path": "/s/checkpoints/7.zornstate", "bytes": 123, "tick": 40}));
    let run = t.run_env(&["checkpoint", "stored"], &[]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert_eq!(run.stdout, "checkpoint /s/checkpoints/7.zornstate (123 bytes, tick 40)\n");

    scripted_host(&t, "plain", Box::new(|_, _| Some(json!({"ok": false,
        "error": {"code": "E_NO_STORE", "message": "the host was started without --store", "details": {}}}))));
    let v = t.json(&["checkpoint", "plain"], 4);
    assert_eq!(error_code(&v), "E_NO_STORE");
    // Listed in the command table.
    let v = t.json(&["help"], 0);
    assert!(v.to_string().contains("write a durable checkpoint of the live state now"), "{v}");
}

#[test]
fn stop_reports_uncertain_final_checkpoint() {
    let t = Tmp::new("stop");
    scripted_host(&t, "stored", Box::new(|method, _| {
        assert_eq!(method, "shutdown");
        Some(json!({"ok": false, "error": {"code": "E_STORE_WRITE", "message": "journal sync failed",
            "details": {"indeterminate": true}}}))
    }));
    let v = t.json(&["stop", "stored"], 4);
    assert_eq!(error_code(&v), "E_STORE_WRITE");
    assert_eq!(v["error"]["details"], json!({"indeterminate": true}));
    assert!(v.get("result").is_none());
}

// ---- Host command line ------------------------------------------------------------------------

#[test]
fn run_passes_the_store_to_the_host() {
    let t = Tmp::new("argv");
    let (host, record) = recording_host(&t);
    let state = t.path("state");
    let env = [("ZORN_HOST", host.to_str().unwrap()), ("XDG_STATE_HOME", state.to_str().unwrap())];
    let rt = t.rt().to_str().unwrap().to_string();

    // A stored cell by name: no .so, the explicit directory first.
    let stored = t.path("stored");
    std::fs::create_dir_all(&stored).unwrap();
    std::fs::write(stored.join("journal.ndjson"), "").unwrap();
    let v = t.json_env(&["run", "counter", "--store", "stored", "--restore", "--checkpoint-every", "5", "--paused", "--detach"], &env, 0);
    assert_eq!(recorded(&record), [format!("--store={}", stored.display()), "--expect-cell".into(), "counter".into(),
        "--restore".into(), "--checkpoint-every".into(), "5".into(), "--paused".into(), "--stdout-fd".into(), "2".into(),
        "--socket-dir".into(), rt.clone()]);
    assert_eq!(v["result"]["store"], json!({"dir": "/the/store", "gen": 3, "tick": 42}), "{v}");
    assert_eq!(v["result"]["store_dir"], json!(stored), "{v}");
    assert_eq!(v["result"]["detached"], json!(true));
    // The default directory for a stored cell name.
    let default = state.join("zorn/cells/counter");
    std::fs::create_dir_all(&default).unwrap();
    std::fs::write(default.join("journal.ndjson"), "").unwrap();
    let v = t.json_env(&["run", "counter", "--store"], &env, 0);
    assert_eq!(recorded(&record), [format!("--store={}", default.display()), "--expect-cell".into(), "counter".into(),
        "--stdout-fd".into(), "3".into(), "--stderr-fd".into(), "3".into(), "--socket-dir".into(), rt.clone()]);
    assert_eq!(v["result"]["detached"], json!(false));
    assert_eq!(v["result"]["store"]["gen"], json!(3), "{v}");
    // Human output of a detached run names the store.
    let run = t.run_env(&["run", "counter", "--store=stored", "--detach"], &env);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert!(run.stdout.contains(&format!("\n  store  {}", stored.display())), "{}", run.stdout);
    // Without --store nothing about the store reaches the host or the result.
    if !have_gcc() { eprintln!("skipped: building counter.zorn needs gcc"); return; }
    let counter = fixture("counter.zorn");
    let counter = counter.to_str().unwrap();
    let v = t.json_env(&["run", counter, "--detach"], &env, 0);
    let argv = recorded(&record);
    assert!(argv[0].ends_with(".so") && !argv.iter().any(|a| a.starts_with("--store")), "{argv:?}");
    assert!(v["result"].get("store_dir").is_none(), "{v}");
    // A source file: the default directory for its cell name, after the .so.
    t.json_env(&["run", counter, "--store", "--detach"], &env, 0);
    let argv = recorded(&record);
    assert!(argv[0].ends_with(".so"), "{argv:?}");
    assert_eq!(argv[1..], [format!("--store={}", default.display()), "--stdout-fd".into(), "2".into(), "--socket-dir".into(), rt.clone()]);
    // An explicit relative directory is made absolute against the working directory.
    let v = t.json_env(&["run", counter, "--store", "rel/dir", "--detach"], &env, 0);
    assert_eq!(recorded(&record)[1], format!("--store={}", t.path("rel/dir").display()));
    assert_eq!(v["result"]["store_dir"], json!(t.path("rel/dir")), "{v}");
    assert_eq!(v["result"]["cell_name"], json!("counter"));
    // A raw cell.so: the CLI does not know the name, so the host computes the default.
    let bundle = t.path("c.zornbundle");
    t.json(&["build", counter, "-o", bundle.to_str().unwrap()], 0);
    let so = std::fs::read_dir(&bundle).unwrap().filter_map(|e| e.ok()).map(|e| e.path())
        .find(|p| p.extension().is_some_and(|x| x == "so")).unwrap();
    let v = t.json_env(&["run", so.to_str().unwrap(), "--store", "--detach"], &env, 0);
    assert_eq!(recorded(&record)[1..], ["--store".to_string(), "--stdout-fd".into(), "2".into(), "--socket-dir".into(), rt.clone()]);
    assert_eq!(v["result"]["store_dir"], Value::Null, "{v}");
    // A bundle directory: the cell name comes from its manifest; `--store` before it stays bare.
    t.json_env(&["run", "--store", bundle.to_str().unwrap(), "--detach"], &env, 0);
    assert_eq!(recorded(&record)[1], format!("--store={}", default.display()));
}

#[test]
fn run_forwards_all_host_options_in_both_dt_modes() {
    let t = Tmp::new("host-flags");
    let (host, record) = recording_host(&t);
    let stored = t.path("stored");
    std::fs::create_dir(&stored).unwrap();
    std::fs::write(stored.join("journal.ndjson"), "").unwrap();
    let store_arg = format!("--store={}", stored.display());
    let sockets = t.path("sockets");
    for dt in ["measured", "nominal"] {
        let flags = ["--paused", "--tick-ms", "23", "--dt", dt, "--max-ticks", "7", "--grant", "clock,log",
            "--step-deadline-ms", "83", "--on-fault", "restore", "--check-invariants", "3", "--snapshots", "4",
            "--mem-limit", "4194304", "--request-timeout-ms", "137", "--restore", "--checkpoint-every", "11"];
        let mut args = vec!["run", "counter", "--store", "stored", "--socket-dir", sockets.to_str().unwrap()];
        args.extend(flags);
        t.json_env(&args, &[("ZORN_HOST", host.to_str().unwrap())], 0);
        let mut expected = vec![store_arg.as_str(), "--expect-cell", "counter"];
        expected.extend(flags);
        expected.extend(["--stdout-fd", "3", "--stderr-fd", "3", "--socket-dir", sockets.to_str().unwrap()]);
        assert_eq!(recorded(&record), expected, "--dt {dt}");
    }
}

// ---- Live (production host with store support) ------------------------------------------------

fn production_host() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("ZORN_HOST").filter(|p| !p.is_empty()) { return Some(PathBuf::from(p)); }
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../runtime/build/zorn-host");
    p.is_file().then_some(p)
}

/// The production host, when it exists and accepts `--store`.
fn store_host() -> Option<PathBuf> {
    let Some(host) = production_host() else {
        eprintln!("skipped: no zorn-host built (runtime/build/zorn-host or $ZORN_HOST)");
        return None;
    };
    let supported = Command::new(&host).args(["--store=/nonexistent", "--print-platform"]).stdout(Stdio::null())
        .stderr(Stdio::null()).status().is_ok_and(|s| s.success());
    if !supported { eprintln!("skipped: {} does not support --store yet; live store tests run once it does", host.display()); }
    supported.then_some(host)
}

fn live_run(t: &Tmp, host: &Path, args: &[&str]) -> Option<Value> {
    let mut launch = vec!["--json", "run"];
    launch.extend_from_slice(args);
    let state_home = t.path("state");
    let run = t.run_env(&launch, &[("ZORN_HOST", host.to_str().unwrap()),
        ("XDG_STATE_HOME", state_home.to_str().unwrap())]);
    let mut v = run.envelope("run");
    if error_code(&v) == "E_TARGET_UNSUPPORTED" {
        assert_eq!(run.code, Some(4), "{v}\nstderr: {}", run.stderr);
        eprintln!("skipped: the zorn-host profile is not admitted (E_TARGET_UNSUPPORTED); live store tests run once it is");
        return None;
    }
    assert_eq!(run.code, Some(0), "{v}\nstderr: {}", run.stderr);
    Some(v["result"].take())
}

#[test]
fn live_checkpoint_and_restore() {
    let Some(host) = store_host() else { return };
    let t = Tmp::new("live");
    let env = [("ZORN_HOST", host.to_str().unwrap())];
    let store = t.path("store");
    let store_s = store.to_str().unwrap();
    let counter = fixture("counter.zorn");
    let Some(r) = live_run(&t, &host, &[counter.to_str().unwrap(), "--store", store_s, "--paused", "--detach"])
        else { return };
    assert!(r["store"].is_object(), "{r}");
    assert_eq!(r["store_dir"], json!(store));
    t.json_env(&["tick", "counter", "3"], &env, 0);
    let c = t.json_env(&["checkpoint", "counter"], &env, 0)["result"].clone();
    assert!(Path::new(c["path"].as_str().unwrap()).starts_with(store.join("checkpoints")), "{c}");
    assert!(c["bytes"].as_u64().unwrap() > 0, "{c}");
    t.json_env(&["tick", "counter", "1"], &env, 0);
    let checkpoints = store.join("checkpoints");
    let saved = store.join("saved-checkpoints");
    std::fs::rename(&checkpoints, &saved).unwrap();
    assert_eq!(error_code(&t.json_env(&["stop", "counter"], &env, 4)), "E_STORE_WRITE");
    std::fs::rename(saved, checkpoints).unwrap();
    let before = t.json_env(&["inspect", "counter", "--brief"], &env, 0)["result"].clone();
    assert_eq!(before["tick"], json!(4));
    assert_eq!(t.json_env(&["stop", "counter"], &env, 0)["result"]["stopped"], json!(true));

    let v = t.json_env(&["run", "counter", "--store", store_s, "--restore", "--paused", "--detach"], &env, 0);
    assert!(v["result"]["store"].is_object(), "{v}");
    let after = t.json_env(&["inspect", "counter", "--brief"], &env, 0)["result"].clone();
    assert_eq!((&after["generation"], &after["tick"]), (&before["generation"], &before["tick"]), "{before}\n{after}");
    assert_eq!(t.json_env(&["stop", "counter"], &env, 0)["result"]["stopped"], json!(true));
}

/// `run <cell-name> --store DIR` from another directory: a wrong name is refused by the host
/// under the store lock before anything is written; the right name restarts with and without
/// `--restore` (tk-a881a9).
#[test]
fn live_run_by_name_checks_the_stored_cell() {
    let Some(host) = store_host() else { return };
    let t = Tmp::new("named");
    let env = [("ZORN_HOST", host.to_str().unwrap())];
    let store = t.path("store");
    let store_s = store.to_str().unwrap();
    let counter = fixture("counter.zorn");
    if live_run(&t, &host, &[counter.to_str().unwrap(), "--store", store_s, "--paused", "--detach"]).is_none() { return; }
    t.json_env(&["tick", "counter", "3"], &env, 0);
    assert_eq!(t.json_env(&["stop", "counter"], &env, 0)["result"]["stopped"], json!(true));

    let elsewhere = t.path("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    let run_from = |args: &[&str]| {
        let out = Command::new(BIN).arg("--json").arg("run").args(args).envs(env).env("ZORN_RUNTIME_DIR", t.rt())
            .current_dir(&elsewhere).stdin(Stdio::null()).output().unwrap();
        let run = Run { code: out.status.code(), stdout: String::from_utf8_lossy(&out.stdout).into(),
            stderr: String::from_utf8_lossy(&out.stderr).into() };
        (run.code, run.envelope("run"), run.stderr)
    };
    let snapshot = || {
        let mut files: Vec<_> = std::fs::read_dir(store.join("checkpoints")).unwrap().map(|e| e.unwrap().file_name()).collect();
        files.sort();
        (std::fs::read(store.join("journal.ndjson")).unwrap(), std::fs::read(store.join("HEAD")).unwrap(), files)
    };
    let before = snapshot();
    for restore in [false, true] {
        let mut args = vec!["countr", "--store", store_s, "--paused", "--detach"];
        if restore { args.push("--restore"); }
        let (code, v, stderr) = run_from(&args);
        assert_eq!(code, Some(4), "{v}\nstderr: {stderr}");
        assert_eq!(error_code(&v), "E_STORE_MISMATCH", "{v}");
        let details = &v["error"]["details"];
        assert_eq!((&details["cell_name"], &details["store_cell_name"]), (&json!("countr"), &json!("counter")), "{v}");
        assert_eq!(details["store_dir"], json!(store), "{v}");
        assert!(t.sidecar_pids().is_empty(), "no host may stay running");
        assert!(snapshot() == before, "a refused start changed the store");
    }

    // The matching name, from another directory: restored at tick 3, then reinitialized at tick 0.
    for (restore, tick) in [(true, 3), (false, 0)] {
        let mut args = vec!["counter", "--store", store_s, "--paused", "--detach"];
        if restore { args.push("--restore"); }
        let (code, v, stderr) = run_from(&args);
        assert_eq!(code, Some(0), "{v}\nstderr: {stderr}");
        assert_eq!(v["result"]["store_dir"], json!(store), "{v}");
        let state = t.json_env(&["state", "counter", "--path", "count"], &env, 0)["result"].clone();
        assert_eq!(state["value"], json!(tick), "{state}");
        assert_eq!(t.json_env(&["inspect", "counter", "--brief"], &env, 0)["result"]["tick"], json!(tick));
        assert_eq!(t.json_env(&["stop", "counter"], &env, 0)["result"]["stopped"], json!(true));
    }
}

#[test]
fn live_checkpoint_without_store_is_refused() {
    let Some(host) = store_host() else { return };
    let t = Tmp::new("no-store");
    let counter = fixture("counter.zorn");
    if live_run(&t, &host, &[counter.to_str().unwrap(), "--paused", "--detach"]).is_none() { return; }
    assert_eq!(error_code(&t.json(&["checkpoint", "counter"], 4)), "E_NO_STORE");
    t.json(&["stop", "counter"], 0);
}

#[test]
fn live_checkpoint_every_records_the_requested_cadence() {
    let Some(host) = store_host() else { return };
    let t = Tmp::new("cadence");
    let counter = fixture("counter.zorn");
    let Some(r) = live_run(&t, &host, &[counter.to_str().unwrap(), "--store", "selected",
        "--checkpoint-every", "2", "--tick-ms", "1", "--max-ticks", "5"]) else { return };
    assert_eq!(r["exit_status"], json!(0));

    let store = t.path("selected");
    assert_periodic_ticks(&store);
}

fn assert_periodic_ticks(store: &Path) {
    let journal = std::fs::read_to_string(store.join("journal.ndjson")).unwrap();
    let ticks: Vec<u64> = journal.lines().filter_map(|line| {
        let record: Value = serde_json::from_str(line).unwrap();
        if record["type"] != "checkpoint" || record["reason"] != "periodic" { return None; }
        let seq = record["seq"].as_u64().unwrap();
        let checkpoint = std::fs::metadata(store.join(format!("checkpoints/{seq}.zornstate"))).unwrap();
        assert_eq!(json!(checkpoint.len()), record["bytes"], "{record}");
        Some(record["tick"].as_u64().unwrap())
    }).collect();
    assert_eq!(ticks, [2, 4], "{journal}");
}

#[test]
fn live_store_restores_after_kill_from_another_working_directory() {
    let Some(host) = store_host() else { return };
    let t = Tmp::new("before-kill");
    let other = Tmp::new("after-kill");
    let counter = fixture("counter.zorn");
    let store = t.path("selected");
    let Some(r) = live_run(&t, &host, &[counter.to_str().unwrap(), "--store", "selected", "--paused", "--detach",
        "--checkpoint-every", "2", "--tick-ms", "60000"]) else { return };
    assert_eq!(r["store_dir"], json!(store));
    let mutation = "state.count = state.count + 40;";
    t.json(&["exec", "counter", mutation], 0);
    let checkpoint = t.json(&["checkpoint", "counter"], 0);
    assert_eq!(checkpoint["result"]["tick"], json!(0));
    let batch = t.json(&["tick", "counter", "5"], 0);
    assert_eq!(batch["result"], json!({"tick": 5, "ticks_run": 5, "status": "paused"}));
    assert_periodic_ticks(&store);
    let before = t.json(&["history", "counter"], 0);
    assert!(before["result"]["entries"].as_array().unwrap().iter()
        .any(|e| e["kind"] == "exec" && e["source"] == mutation), "{before}");

    let pid = i32::try_from(r["pid"].as_u64().unwrap()).unwrap();
    // SAFETY: this is the PID of the detached host just started by this test.
    assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
    // Wait for the dead writer to lose its lock, even if its parent has not reaped it yet.
    let lock = std::fs::OpenOptions::new().write(true).open(store.join("lock")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) => assert!(Instant::now() < deadline, "killed host still holds the store lock"),
            Err(e) => panic!("checking the store lock: {e}"),
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(lock);
    let stale = t.rt().join(format!("{}.json", r["id"].as_str().unwrap()));
    std::fs::remove_file(stale).unwrap();

    let r = live_run(&other, &host, &["counter", "--store", store.to_str().unwrap(), "--restore", "--paused", "--detach"])
        .expect("the same host already started from the selected store");
    assert_eq!(r["store_dir"], json!(store));
    assert_eq!(r["store"]["restored"], json!(true));
    assert_eq!(r["store"]["tick"], json!(4));
    let ls = other.json(&["list"], 0);
    assert_eq!(ls["result"]["processes"][0]["project_dir"], json!(other.dir.canonicalize().unwrap()));
    assert_eq!(other.json(&["state", "counter"], 0)["result"]["value"], json!({"count": 44, "step_size": 1}));
    assert_eq!(other.json(&["history", "counter"], 0)["result"], before["result"]);
    other.json(&["stop", "counter"], 0);
}

#[test]
fn offline_store_inspects_and_diffs_published_checkpoints_without_repairs() {
    let Some(host) = store_host() else { return };
    let t = Tmp::new("offline");
    let counter = fixture("counter.zorn");
    let Some(started) = live_run(&t, &host, &[counter.to_str().unwrap(), "--store=store", "--paused", "--detach"]) else { return };
    assert_eq!(error_code(&t.json(&["store", "list", "store"], 4)), "E_STORE_LOCKED");
    let patch = std::fs::read_to_string(fixture("patch_step3.zorn")).unwrap()
        .replace("{{ir_hash}}", started["ir_hash"].as_str().unwrap());
    t.write("edit.zorn", &patch);
    t.json(&["patch", "counter", "edit.zorn", "--probation-ticks", "0"], 0);
    t.json(&["tick", "counter", "1"], 0);
    let mid = t.json(&["checkpoint", "counter"], 0);
    let mid = Path::new(mid["result"]["path"].as_str().unwrap()).file_stem().unwrap().to_str().unwrap();
    t.json(&["tick", "counter", "1"], 0);
    t.json(&["stop", "counter"], 0);

    let store = t.path("store");
    let journal = store.join("journal.ndjson");
    std::fs::OpenOptions::new().append(true).open(&journal).unwrap().write_all(b"{torn").unwrap();
    std::fs::write(store.join("HEAD"), "stale\n").unwrap();
    // Include directory entries, file contents and mtimes: detecting repair-by-replacement matters too.
    fn snapshot(root: &Path) -> Vec<(PathBuf, std::time::SystemTime, Vec<u8>)> {
        let mut files = vec![];
        for entry in std::fs::read_dir(root).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() { files.extend(snapshot(&path)); }
            let bytes = if path.is_file() { std::fs::read(&path).unwrap() } else { vec![] };
            files.push((path.clone(), path.metadata().unwrap().modified().unwrap(), bytes));
        }
        files.sort_by(|a,b| a.0.cmp(&b.0));
        files
    }
    let before = snapshot(&store);
    let list = t.json(&["store", "list", "store"], 0);
    let commits = list["result"]["commits"].as_array().unwrap();
    assert_eq!(commits.len(), 2);
    let first = commits[0]["gen"].to_string();
    let last = commits[1]["gen"].to_string();
    let seq = commits[0]["seq"].to_string();
    assert_eq!(t.json(&["store", "state", "store", &seq], 0)["result"]["value"], json!({"count":0,"step_size":1}));
    assert_eq!(t.json(&["store", "state", "store", mid], 0)["result"]["value"]["count"], 3);
    let diff = t.json(&["store", "diff", "store", &first, &last], 0);
    assert_eq!(diff["result"]["from"]["tick"], 0);
    assert_eq!(diff["result"]["to"]["tick"], 2);
    assert_eq!(diff["result"]["changes"], json!([{"path":["count"],"before":0,"after":6}]));
    assert_eq!(error_code(&t.json(&["store", "state", "store", "9999999"], 3)), "E_TARGET_NOT_FOUND");
    assert_eq!(error_code(&t.json(&["store", "diff", "store", &first, "9999999"], 3)), "E_TARGET_NOT_FOUND");
    assert!(snapshot(&store) == before, "offline reader changed the store");

    // Keep the advertised type hash and native byte layout, but mislabel a reflected field.
    let manifest = store.join("artifacts").join(commits[0]["artifact"].as_str().unwrap()).join("manifest.json");
    let original = std::fs::read(&manifest).unwrap();
    let mut renamed: Value = serde_json::from_slice(&original).unwrap();
    let state_hash = commits[0]["state_type_hash"].as_str().unwrap();
    renamed["types"][state_hash]["fields"][0]["name"] = json!("not_count");
    std::fs::write(&manifest, renamed.to_string()).unwrap();
    assert_eq!(error_code(&t.json(&["store", "state", "store", &seq], 4)), "E_CHECKPOINT_LINEAGE_BROKEN");
    std::fs::write(&manifest, original).unwrap();

    let path = store.join(format!("checkpoints/{seq}.zornstate"));
    let mut bytes = std::fs::read(&path).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    std::fs::write(&path, bytes).unwrap();
    let corrupt = snapshot(&store);
    assert_eq!(error_code(&t.json(&["store", "state", "store", &seq], 4)), "E_CHECKPOINT_INVALID");
    assert!(snapshot(&store) == corrupt, "failed inspection changed the store");
}
