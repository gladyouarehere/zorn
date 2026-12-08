//! Real hosts: started through `zorn run --detach` in a private runtime directory, driven
//! over NDJSON on their Unix socket (DESIGN.md §8.2), and always stopped (killed if need be),
//! also on failure.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::pipeline::ms_since;

/// Tools, directories and cleanup of one benchmark run.
#[derive(Clone)]
pub struct Env {
    pub zorn: PathBuf,
    pub host: PathBuf,
    /// Private `ZORN_RUNTIME_DIR` (short, under /tmp: sockets are limited to 108 bytes).
    pub runtime_dir: PathBuf,
    /// Bundles and units (removed at the end).
    pub scratch: PathBuf,
    /// Durable stores for the checkpoint benchmark: on a disk-backed file system by default.
    pub stores: PathBuf,
}

fn private_dir(base: &Path, prefix: &str) -> Result<PathBuf, String> {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
    for n in 0..100 {
        let dir = base.join(format!("{prefix}{}-{nanos}-{n}", std::process::id()));
        match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("cannot create {}: {e}", dir.display())),
        }
    }
    Err(format!("cannot create a private directory under {}", base.display()))
}

impl Env {
    pub fn new(zorn: PathBuf, host: PathBuf, store_base: &Path) -> Result<Env, String> {
        let runtime_dir = private_dir(Path::new("/tmp"), "albl")?;
        let scratch = private_dir(&std::env::temp_dir(), "zorn-bench-latency-")
            .inspect_err(|_| { let _ = std::fs::remove_dir_all(&runtime_dir); })?;
        let stores = private_dir(store_base, "zorn-bench-latency-stores-")
            .inspect_err(|_| { let _ = std::fs::remove_dir_all(&runtime_dir); let _ = std::fs::remove_dir_all(&scratch); })?;
        Ok(Env { zorn, host, runtime_dir, scratch, stores })
    }

    pub fn new_dir(&self, prefix: &str) -> Result<PathBuf, String> { private_dir(&self.scratch, prefix) }

    pub fn new_store(&self, prefix: &str) -> Result<PathBuf, String> {
        // The host creates the store directory itself.
        let dir = private_dir(&self.stores, prefix)?;
        std::fs::remove_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok(dir)
    }

    /// Runs `zorn --json ARGS`; returns the parsed envelope and the wall time.
    pub fn cli(&self, args: &[&str]) -> Result<(Value, f64), String> {
        let t = Instant::now();
        let out = Command::new(&self.zorn).arg("--json").args(args)
            .env("ZORN_RUNTIME_DIR", &self.runtime_dir).env("ZORN_HOST", &self.host)
            .output().map_err(|e| format!("cannot run {}: {e}", self.zorn.display()))?;
        let ms = ms_since(t);
        let v: Value = serde_json::from_slice(&out.stdout).map_err(|e| format!("zorn {}: not one JSON object ({e}): {}{}",
            args.join(" "), String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))?;
        if v["ok"] != json!(true) || !out.status.success() {
            return Err(format!("zorn {} failed (exit {:?}): {}", args.join(" "), out.status.code(), v));
        }
        Ok((v, ms))
    }

    /// Starts a detached host from a bundle (or with `--store` and `--restore`), returns it and the
    /// spawn-to-ready wall time of `zorn run --detach`.
    pub fn start(&self, target: &Path, flags: &[String]) -> Result<(Host, f64), String> {
        let target = target.to_string_lossy();
        let mut args: Vec<&str> = vec!["run", &target, "--detach"];
        args.extend(flags.iter().map(String::as_str));
        let (v, ms) = self.cli(&args)?;
        let r = &v["result"];
        let pid = r["pid"].as_u64().ok_or("run: no pid")? as u32;
        let socket = PathBuf::from(r["socket"].as_str().ok_or("run: no socket")?);
        let mut host = Host { pid, socket: socket.clone(), conn: None, next_id: 1, stopped: false };
        let stream = UnixStream::connect(&socket).map_err(|e| format!("connect {}: {e}", socket.display()))?;
        stream.set_read_timeout(Some(Duration::from_secs(300))).map_err(|e| e.to_string())?;
        let reader = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
        host.conn = Some((stream, reader));
        Ok((host, ms))
    }

    /// Kills every host still registered in the runtime directory and removes all directories.
    pub fn cleanup(&self) {
        if let Ok(entries) = std::fs::read_dir(&self.runtime_dir) {
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let Some(stem) = name.strip_suffix(".json") else { continue };
                if let Some(pid) = stem.rsplit('-').next().and_then(|p| p.parse::<u32>().ok()) {
                    kill_wait(pid);
                }
            }
        }
        let _ = std::fs::remove_dir_all(&self.runtime_dir);
        let _ = std::fs::remove_dir_all(&self.scratch);
        let _ = std::fs::remove_dir_all(&self.stores);
    }
}

fn alive(pid: u32) -> bool {
    // A zombie still has a /proc entry; detached hosts are reaped by init, not by us.
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| {
        s.rsplit_once(')').and_then(|(_, rest)| rest.split_whitespace().next()).is_some_and(|st| st != "Z")
    })
}

fn wait_gone(pid: u32, limit: Duration) -> bool {
    let t = Instant::now();
    while alive(pid) {
        if t.elapsed() > limit { return false; }
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}

fn kill_wait(pid: u32) {
    if !alive(pid) { return; }
    let _ = Command::new("kill").arg("-9").arg(pid.to_string()).status();
    wait_gone(pid, Duration::from_secs(10));
}

pub struct Host {
    pub pid: u32,
    pub socket: PathBuf,
    conn: Option<(UnixStream, BufReader<UnixStream>)>,
    next_id: u64,
    stopped: bool,
}

impl Host {
    /// Sends one request; returns the reply (`ok` true or false) or a transport error.
    pub fn request(&mut self, method: &str, params: Value, timeout_ms: Option<u64>) -> Result<Value, String> {
        let (writer, reader) = self.conn.as_mut().ok_or("not connected")?;
        let id = format!("b{}", self.next_id);
        self.next_id += 1;
        let mut req = json!({"v": 1, "id": id, "method": method, "params": params});
        if let Some(t) = timeout_ms { req["timeout_ms"] = json!(t); }
        let mut line = req.to_string();
        line.push('\n');
        writer.write_all(line.as_bytes()).map_err(|e| format!("{method}: send: {e}"))?;
        let mut reply = String::new();
        match reader.read_line(&mut reply) {
            Ok(n) if n > 0 && reply.ends_with('\n') => {}
            Ok(_) => return Err(format!("{method}: the host closed the connection")),
            Err(e) => return Err(format!("{method}: read: {e}")),
        }
        let v: Value = serde_json::from_str(&reply).map_err(|e| format!("{method}: bad reply ({e}): {reply}"))?;
        if v["id"] != json!(id) { return Err(format!("{method}: reply for another request: {reply}")); }
        Ok(v)
    }

    /// A request that must succeed; returns its `result`.
    pub fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.call_t(method, params, None)
    }

    pub fn call_t(&mut self, method: &str, params: Value, timeout_ms: Option<u64>) -> Result<Value, String> {
        let v = self.request(method, params, timeout_ms)?;
        if v["ok"] != json!(true) { return Err(format!("{method} refused: {}", v["error"])); }
        Ok(v["result"].clone())
    }

    pub fn tick(&mut self) -> Result<u64, String> {
        self.call("state", json!({"path": "tick"}))?["value"].as_u64().ok_or_else(|| "state tick: not a number".into())
    }

    /// Graceful stop (the final checkpoint is written when a store is configured); kills the
    /// process if it does not exit in time.
    pub fn stop(&mut self) -> Result<(), String> {
        if self.stopped { return Ok(()); }
        self.stopped = true;
        let reply = self.request("shutdown", json!({}), Some(120_000));
        self.conn = None;
        if wait_gone(self.pid, Duration::from_secs(120)) {
            reply.map(|_| ())
        } else {
            kill_wait(self.pid);
            Err(format!("host {} did not exit after shutdown; killed", self.pid))
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        if !self.stopped {
            self.stopped = true;
            let _ = self.request("shutdown", json!({}), Some(5_000));
            self.conn = None;
            if !wait_gone(self.pid, Duration::from_secs(30)) { kill_wait(self.pid); }
        }
    }
}
