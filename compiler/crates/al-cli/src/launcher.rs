//! Locating and starting `agentlang-host` (DESIGN.md §8.3 "`agentlang run` and `agentlang-host`").

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use crate::output::{EXIT_REFUSED, EXIT_TARGET, EXIT_USAGE, Failure};

const HOST: &str = "agentlang-host";
pub const READY_TIMEOUT: Duration = Duration::from_secs(60);
/// The descriptor on which a foreground host writes the program's standard output.
const OUTPUT_FD: i32 = 3;
const ERROR_FD: i32 = 4;

/// `$AGENTLANG_HOST`, else `agentlang-host` next to this executable, else `runtime/build/` of the
/// source checkout this executable (or the working directory) is in. Test harness executables are
/// never selected.
pub fn find_host() -> Result<PathBuf, Failure> {
    let mut tried = Vec::new();
    if let Some(path) = std::env::var_os("AGENTLANG_HOST").filter(|p| !p.is_empty()) {
        let path = PathBuf::from(path);
        if path.is_file() { return Ok(path); }
        return Err(Failure::new(EXIT_TARGET, "E_HOST_NOT_FOUND", format!("$AGENTLANG_HOST names no file: {}", path.display()),
            json!({"tried": [path]})));
    }
    let exe = std::env::current_exe().ok();
    if let Some(dir) = exe.as_deref().and_then(Path::parent) {
        let candidate = dir.join(HOST);
        if candidate.is_file() { return Ok(candidate); }
        tried.push(candidate);
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(exe) = &exe { roots.extend(exe.ancestors().skip(1).map(Path::to_path_buf)); }
    if let Ok(cwd) = std::env::current_dir() { roots.extend(cwd.ancestors().map(Path::to_path_buf)); }
    for root in roots {
        let candidate = root.join("runtime").join("build").join(HOST);
        if candidate.is_file() && root.join("runtime").join("include").join("agentlang_rt.h").is_file() {
            return Ok(candidate);
        }
        if !tried.contains(&candidate) && root.join("runtime").is_dir() { tried.push(candidate); }
    }
    Err(Failure::new(EXIT_TARGET, "E_HOST_NOT_FOUND",
        "cannot find agentlang-host: set $AGENTLANG_HOST, install it next to agentlang, or build the runtime (make -C runtime)",
        json!({"tried": tried})))
}

pub struct Launch<'a> {
    pub host: PathBuf,
    /// The cell binary; `None` runs the stored head of `--store` (DESIGN.md §8.3).
    pub so: Option<&'a Path>,
    /// Host flags, passed through unchanged.
    pub host_args: Vec<String>,
    pub runtime_dir: PathBuf,
    pub detach: bool,
    pub json: bool,
    /// How long to wait for the ready line; `None` waits until the host exits (a run-once
    /// program runs before its ready line, DESIGN.md §10.6.1).
    pub ready_timeout: Option<Duration>,
    /// The program's arguments (DESIGN.md §10.6.5), passed as `--arg VALUE` pairs.
    pub program_args: Vec<std::ffi::OsString>,
}

/// The host's ready line.
pub struct Ready {
    pub pid: u32,
    pub cell_name: String,
    pub socket: String,
    /// The `store` member of the ready line, verbatim; `None` without a store.
    pub store: Option<Value>,
    /// The program ran once and the host is exiting (DESIGN.md §10.6.1).
    pub run_once: bool,
}

fn parse_ready(line: &str) -> Option<Ready> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    if v["ready"] != json!(true) { return None; }
    Some(Ready { pid: u32::try_from(v["pid"].as_u64()?).ok()?, cell_name: v["cell_name"].as_str()?.into(),
        socket: v["socket"].as_str()?.into(), store: v.get("store").filter(|s| !s.is_null()).cloned(),
        run_once: v["run_once"] == json!(true) })
}

fn starts_run_once(line: &str) -> bool {
    serde_json::from_str::<Value>(line).is_ok_and(|v| v["initializing"] == true && v["run_once"] == true)
}

/// The last structured `{"ok": false, "error": …}` line the host printed on stderr.
fn host_error(lines: &[String]) -> Option<Value> {
    lines.iter().rev().filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok())
        .find(|v| v["ok"] == json!(false) && v["error"]["code"].is_string()).map(|v| v["error"].clone())
}

fn status_json(status: Option<ExitStatus>) -> Value {
    use std::os::unix::process::ExitStatusExt;
    match status {
        None => Value::Null,
        Some(s) => json!({"code": s.code(), "signal": s.signal()}),
    }
}

/// A failure of the host before its ready line or after a failing exit.
fn start_failure(stderr: &[String], status: Option<ExitStatus>, what: &str) -> Failure {
    let tail: Vec<&String> = stderr.iter().rev().take(20).collect::<Vec<_>>().into_iter().rev().collect();
    if let Some(error) = host_error(stderr) {
        let mut f = crate::client::refusal(&error);
        f.exit = if f.code == "E_USAGE" { EXIT_USAGE } else { EXIT_REFUSED };
        if let Some(d) = f.details.as_object_mut() { d.insert("host_exit".into(), status_json(status)); }
        return f;
    }
    Failure::new(EXIT_TARGET, if what == "start" { "E_HOST_START" } else { "E_HOST_EXIT" },
        if what == "start" { "agentlang-host exited before it was ready" } else { "agentlang-host exited with a failure" },
        json!({"host_exit": status_json(status), "stderr": tail}))
}

fn kill_and_reap(child: &mut Child) -> Option<ExitStatus> {
    let _ = child.kill();
    child.wait().ok()
}

/// Waits for the ready line on the host's stdout; later stdout lines go to `forward`.
fn spawn_stdout_reader(stdout: impl Read + Send + 'static, forward_to_stdout: Option<bool>) -> mpsc::Receiver<Option<String>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut ready_sent = false;
        loop {
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => { if !ready_sent { let _ = tx.send(None); } return; }
                Ok(_) => {}
            }
            if !ready_sent && starts_run_once(&line) {
                let _ = tx.send(Some(line));
                continue;
            }
            if !ready_sent && parse_ready(&line).is_some() {
                ready_sent = true;
                let _ = tx.send(Some(line));
                if forward_to_stdout.is_none() { return; }
                continue;
            }
            match forward_to_stdout {
                Some(true) => { let mut o = std::io::stdout().lock(); let _ = o.write_all(line.as_bytes()); let _ = o.flush(); }
                _ => { let _ = std::io::stderr().lock().write_all(line.as_bytes()); }
            }
        }
    });
    rx
}

/// The host command line. `--socket-dir DIR` stays the final pair: test cleanup identifies the
/// hosts of a runtime directory by it, so program descriptors come before it.
fn command(l: &Launch, stdout_fd: i32, stderr_fd: i32) -> Command {
    let mut cmd = Command::new(&l.host);
    if let Some(so) = l.so { cmd.arg(so); }
    cmd.args(["--cli-launch", if l.detach { "detached" } else { "foreground" }]);
    cmd.args(&l.host_args);
    for value in &l.program_args { cmd.arg("--arg").arg(value); }
    cmd.arg("--stdout-fd").arg(stdout_fd.to_string());
    if stderr_fd != libc::STDERR_FILENO { cmd.arg("--stderr-fd").arg(stderr_fd.to_string()); }
    cmd.arg("--socket-dir").arg(&l.runtime_dir);
    cmd
}

fn ready_line(rx: &mpsc::Receiver<Option<String>>, timeout: Option<Duration>) -> Option<Ready> {
    let line = match timeout { Some(t) => rx.recv_timeout(t).ok().flatten(), None => rx.recv().ok().flatten() }?;
    let line = if starts_run_once(&line) { rx.recv().ok().flatten()? } else { line };
    parse_ready(&line)
}

/// Pass a CLI descriptor directly to the host without sending bytes through the CLI's
/// line-oriented ready and diagnostic readers. Returns the parent's copy to close after spawn.
fn pass_descriptor(cmd: &mut Command, source: i32, destination: i32, name: &str) -> Result<std::os::fd::OwnedFd, Failure> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    // SAFETY: fcntl(F_DUPFD_CLOEXEC) has no memory-safety preconditions; the copy
    // is a new descriptor above both destinations.
    let copy = unsafe { libc::fcntl(source, libc::F_DUPFD_CLOEXEC, 10) };
    if copy < 0 {
        return Err(Failure::io(Path::new(name), "pass the program stream to the host", &std::io::Error::last_os_error()));
    }
    // SAFETY: `copy` was just returned by fcntl and is owned by nothing else.
    let owned = unsafe { OwnedFd::from_raw_fd(copy) };
    let raw = owned.as_raw_fd();
    // SAFETY: dup2(2) is async-signal-safe and the result is inherited across exec.
    unsafe {
        cmd.pre_exec(move || {
            if libc::dup2(raw, destination) < 0 { return Err(std::io::Error::last_os_error()); }
            Ok(())
        });
    }
    Ok(owned)
}

fn ensure_dir(dir: &Path) {
    // The host checks ownership and mode itself; this only lets the launch log live beside the socket.
    let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir);
}

/// Starts the host detached and returns once its socket is ready. Its stderr goes to
/// `<runtime_dir>/<cell>-<pid>.log`, which `agentlang list` removes once the process is gone.
pub fn detach(l: &Launch) -> Result<(Ready, PathBuf), Failure> {
    ensure_dir(&l.runtime_dir);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let temp_log = l.runtime_dir.join(format!(".launch-{}-{nanos}.tmplog", std::process::id()));
    let log = File::create(&temp_log).map_err(|e| Failure::io(&temp_log, "create the launch log", &e))?;
    // The program's standard output goes to the launch log with the host's log (§10.6.1).
    let mut cmd = command(l, libc::STDERR_FILENO, libc::STDERR_FILENO);
    // Its own process group: a later Ctrl-C in this terminal does not reach the detached host.
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(log).process_group(0);
    let mut child = cmd.spawn().map_err(|e| {
        let _ = std::fs::remove_file(&temp_log);
        Failure::new(EXIT_TARGET, "E_HOST_START", format!("cannot start {}: {e}", l.host.display()), json!({"host": l.host}))
    })?;
    let rx = spawn_stdout_reader(child.stdout.take().expect("piped"), None);
    let ready = ready_line(&rx, l.ready_timeout);
    let Some(ready) = ready else {
        let status = kill_and_reap(&mut child);
        let text = std::fs::read_to_string(&temp_log).unwrap_or_default();
        let _ = std::fs::remove_file(&temp_log);
        let lines: Vec<String> = text.lines().map(String::from).collect();
        return Err(start_failure(&lines, status, "start"));
    };
    let log_path = l.runtime_dir.join(format!("{}-{}.log", ready.cell_name, ready.pid));
    let log_path = if std::fs::rename(&temp_log, &log_path).is_ok() { log_path } else { temp_log };
    Ok((ready, log_path))
}

/// Runs the host in the foreground until it exits. Its log passes through on stderr; Ctrl-C reaches
/// the host, which shuts down cleanly, while this process ignores it and waits.
pub fn foreground(l: &Launch, on_ready: impl FnOnce(&Ready)) -> Result<(Ready, ExitStatus), Failure> {
    let mut cmd = command(l, OUTPUT_FD, if l.json { OUTPUT_FD } else { ERROR_FD });
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    // From here on a terminal's Ctrl-C is for the host, which shuts down cleanly; this process
    // waits for it and reports. The child starts with the default disposition again.
    // SAFETY: signal(2) with SIG_IGN / SIG_DFL has no preconditions and is async-signal-safe, so it
    // may run between fork and exec.
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_IGN);
        cmd.pre_exec(|| {
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            Ok(())
        });
    }
    // JSON sends both program output streams to this CLI's stderr.
    let (source, name) = if l.json { (libc::STDERR_FILENO, "<stderr>") } else { (libc::STDOUT_FILENO, "<stdout>") };
    let output = pass_descriptor(&mut cmd, source, OUTPUT_FD, name)?;
    let error = if l.json { None } else { Some(pass_descriptor(&mut cmd, libc::STDERR_FILENO, ERROR_FD, "<stderr>")?) };
    let mut child = cmd.spawn().map_err(|e| Failure::new(EXIT_TARGET, "E_HOST_START",
        format!("cannot start {}: {e}", l.host.display()), json!({"host": l.host})))?;
    drop(output);
    drop(error);
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let stderr = child.stderr.take().expect("piped");
    let sink = Arc::clone(&lines);
    let stderr_thread = std::thread::spawn(move || {
        let mut reader = BufReader::new(stderr);
        loop {
            let mut line = String::new();
            match reader.read_line(&mut line) { Ok(0) | Err(_) => return, Ok(_) => {} }
            let _ = std::io::stderr().lock().write_all(line.as_bytes());
            let mut kept = sink.lock().unwrap_or_else(|e| e.into_inner());
            if kept.len() >= 200 { kept.remove(0); }
            kept.push(line.trim_end().to_string());
        }
    });
    let rx = spawn_stdout_reader(child.stdout.take().expect("piped"), Some(!l.json));
    let ready = ready_line(&rx, l.ready_timeout);
    let Some(ready) = ready else {
        let status = kill_and_reap(&mut child);
        let _ = stderr_thread.join();
        let kept = lines.lock().unwrap_or_else(|e| e.into_inner()).clone();
        return Err(start_failure(&kept, status, "start"));
    };
    on_ready(&ready);
    let status = child.wait().map_err(|e| Failure::internal(format!("cannot wait for the host: {e}")))?;
    let _ = stderr_thread.join();
    // After its ready line, a run-once host exits with the program's own status (§10.6.5).
    if !status.success() && !(ready.run_once && status.code().is_some()) {
        let kept = lines.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let mut f = start_failure(&kept, Some(status), "exit");
        if let Some(d) = f.details.as_object_mut() {
            d.insert("pid".into(), json!(ready.pid));
            d.insert("cell_name".into(), json!(ready.cell_name));
        }
        return Err(f);
    }
    Ok((ready, status))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_once_start_disables_only_the_remaining_ready_timeout() {
        let (tx, rx) = mpsc::channel();
        tx.send(Some(r#"{"initializing":true,"run_once":true}"#.into())).unwrap();
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            tx.send(Some(r#"{"ready":true,"pid":1,"cell_name":"main","socket":"test","run_once":true}"#.into())).unwrap();
        });
        assert!(ready_line(&rx, Some(Duration::from_millis(10))).unwrap().run_once);
        writer.join().unwrap();

        let (tx, rx) = mpsc::channel();
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            drop(tx);
        });
        assert!(ready_line(&rx, Some(Duration::from_millis(10))).is_none());
        writer.join().unwrap();
    }
}
