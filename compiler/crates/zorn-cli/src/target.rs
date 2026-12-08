//! Runtime discovery (DESIGN.md §8.1) and target resolution (§8.3).

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::output::{Ctx, EXIT_TARGET, Failure};

/// The runtime directory, resolved exactly as the host resolves it: `--socket-dir`, then
/// `$ZORN_RUNTIME_DIR`, then `$XDG_RUNTIME_DIR/zorn`, then `/tmp/zorn-$UID`.
pub fn runtime_dir(ctx: &Ctx) -> PathBuf {
    let env = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    let dir = if let Some(dir) = &ctx.socket_dir {
        dir.clone()
    } else if let Some(dir) = env("ZORN_RUNTIME_DIR") {
        PathBuf::from(dir)
    } else if let Some(xdg) = env("XDG_RUNTIME_DIR") {
        PathBuf::from(xdg).join("zorn")
    } else {
        // SAFETY: getuid has no preconditions and cannot fail.
        PathBuf::from(format!("/tmp/zorn-{}", unsafe { libc::getuid() }))
    };
    if dir.is_absolute() { dir } else { std::env::current_dir().map(|cwd| cwd.join(&dir)).unwrap_or(dir) }
}

/// A running process as described by its sidecar.
#[derive(Debug, Clone)]
pub struct Process {
    pub pid: u32,
    pub cell_name: String,
    pub socket: PathBuf,
    pub sidecar: Option<PathBuf>,
    pub sidecar_json: Value,
}

impl Process {
    pub fn id(&self) -> String { format!("{}-{}", self.cell_name, self.pid) }

    pub fn to_json(&self) -> Value {
        let mut v = if self.sidecar_json.is_object() { self.sidecar_json.clone() } else { json!({}) };
        v["pid"] = json!(self.pid);
        v["cell_name"] = json!(self.cell_name);
        v["socket"] = json!(self.socket);
        v["id"] = json!(self.id());
        v["sidecar"] = json!(self.sidecar);
        v
    }
}

/// Whether a process with this pid exists (possibly owned by someone else).
pub fn pid_alive(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
    if pid <= 0 { return false; }
    // SAFETY: kill with signal 0 only checks for existence and permission.
    let rc = unsafe { libc::kill(pid, 0) };
    rc == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

/// The result of scanning the runtime directory.
pub struct Scan {
    pub dir: PathBuf,
    pub live: Vec<Process>,
    /// Sidecars of dead processes that were removed, with their sockets.
    pub reaped: Vec<Value>,
}

/// `<name>-<pid>` split at the last dash.
fn split_id(stem: &str) -> Option<(&str, u32)> {
    let (name, pid) = stem.rsplit_once('-')?;
    if name.is_empty() || pid.is_empty() || !pid.bytes().all(|b| b.is_ascii_digit()) { return None; }
    Some((name, pid.parse().ok()?))
}

/// Reads every sidecar, drops and removes those of dead processes, and removes launch logs of
/// processes that no longer exist.
pub fn scan(ctx: &Ctx) -> Result<Scan, Failure> {
    let dir = runtime_dir(ctx);
    let mut out = Scan { dir: dir.clone(), live: Vec::new(), reaped: Vec::new() };
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(Failure::io(&dir, "read the runtime directory", &e)),
    };
    let mut names: Vec<String> = entries.filter_map(|e| e.ok()).filter_map(|e| e.file_name().into_string().ok()).collect();
    names.sort();
    for name in &names {
        if let Some(stem) = name.strip_suffix(".log") && let Some((_, pid)) = split_id(stem) && !pid_alive(pid) {
            let _ = std::fs::remove_file(dir.join(name));
            continue;
        }
        let Some(stem) = name.strip_suffix(".json") else { continue };
        let Some((cell, pid)) = split_id(stem) else { continue };
        let path = dir.join(name);
        let parsed: Option<Value> = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok());
        let socket = parsed.as_ref().and_then(|v| v["socket"].as_str()).map(PathBuf::from)
            .unwrap_or_else(|| dir.join(format!("{stem}.sock")));
        let cell_name = parsed.as_ref().and_then(|v| v["cell_name"].as_str()).unwrap_or(cell).to_string();
        let sidecar_pid = parsed.as_ref().and_then(|v| v["pid"].as_u64()).and_then(|p| u32::try_from(p).ok()).unwrap_or(pid);
        if pid_alive(sidecar_pid) {
            out.live.push(Process { pid: sidecar_pid, cell_name, socket, sidecar: Some(path),
                sidecar_json: parsed.unwrap_or(Value::Null) });
        } else {
            // Only the socket named after this sidecar, in this directory, is ever removed.
            let own_socket = dir.join(format!("{stem}.sock"));
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_file(&own_socket);
            out.reaped.push(json!({"pid": sidecar_pid, "cell_name": cell_name, "sidecar": path, "socket": own_socket}));
        }
    }
    Ok(out)
}

fn listing(scan: &Scan) -> Value {
    Value::Array(scan.live.iter().map(|p| json!({"id": p.id(), "pid": p.pid, "cell_name": p.cell_name, "socket": p.socket})).collect())
}

/// Resolves a cell name, `<name>-<pid>`, a pid, or a socket path to one live process.
pub fn resolve(ctx: &Ctx, target: &str) -> Result<Process, Failure> {
    let not_found = |dir: &Path, running: Value, why: &str| Failure::new(EXIT_TARGET, "E_TARGET_NOT_FOUND",
        format!("no running process matches {target:?}{why}"),
        json!({"target": target, "runtime_dir": dir, "running": running}));
    if target.is_empty() {
        return Err(Failure::usage("the target must not be empty", "<target>: cell name, <name>-<pid>, pid or socket path"));
    }
    if target.contains('/') || target.ends_with(".sock") {
        let path = Path::new(target);
        let path = if path.is_absolute() { path.to_path_buf() } else {
            std::env::current_dir().map(|c| c.join(path)).unwrap_or_else(|_| path.to_path_buf())
        };
        if !path.exists() { return Err(not_found(&runtime_dir(ctx), json!([]), " (no such socket)")); }
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let (cell, pid) = split_id(stem).unwrap_or((stem, 0));
        return Ok(Process { pid, cell_name: cell.to_string(), socket: path, sidecar: None, sidecar_json: Value::Null });
    }
    let scan = scan(ctx)?;
    if target.bytes().all(|b| b.is_ascii_digit()) {
        return match scan.live.iter().find(|p| p.pid.to_string() == target) {
            Some(p) => Ok(p.clone()),
            None => Err(not_found(&scan.dir, listing(&scan), "")),
        };
    }
    if let Some(p) = scan.live.iter().find(|p| p.id() == target) { return Ok(p.clone()); }
    let matches: Vec<&Process> = scan.live.iter().filter(|p| p.cell_name == target).collect();
    match matches.as_slice() {
        [] => Err(not_found(&scan.dir, listing(&scan), "")),
        [p] => Ok((*p).clone()),
        many => Err(Failure::new(EXIT_TARGET, "E_TARGET_AMBIGUOUS",
            format!("{} processes run cell {target:?}; name one as <name>-<pid>", many.len()),
            json!({"target": target, "candidates": many.iter().map(|p| json!({"id": p.id(), "pid": p.pid, "socket": p.socket})).collect::<Vec<_>>()}))),
    }
}
