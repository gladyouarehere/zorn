use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use al_cli::managed_wire::SubmitParams;
use al_cli::pipeline::Scratch;
use serde_json::{Value, json};

const BWRAP: &str = "/usr/bin/bwrap";

/// The deployment prerequisite, or `false` after reporting it as unavailable (only if acknowledged).
pub(super) fn sandbox() -> bool {
    let probe = Command::new(BWRAP).args(["--unshare-all", "--unshare-user", "--disable-userns", "--die-with-parent",
        "--ro-bind", "/usr", "/usr", "--symlink", "usr/bin", "/bin", "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib", "/lib64",
        "--size", "65536", "--tmpfs", "/job", "/usr/bin/true"]).output();
    let problem = match probe {
        Ok(out) if out.status.success() => return true,
        Ok(out) => format!("bubblewrap cannot create the sandbox: {}", String::from_utf8_lossy(&out.stderr)),
        Err(e) => format!("cannot run {BWRAP}: {e}"),
    };
    if std::env::var("AGENTLANG_MANAGED_SANDBOX_UNAVAILABLE").as_deref() == Ok("acknowledged") {
        eprintln!("UNAVAILABLE (deployment prerequisite, not an isolation pass): {problem}");
        return false;
    }
    panic!("managed build sandbox unavailable: {problem}");
}

fn host_binary() -> PathBuf {
    let host = std::env::var_os("AGENTLANG_HOST").filter(|p| !p.is_empty()).map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../runtime/build/agentlang-host"));
    host.canonicalize().unwrap_or_else(|e| panic!("{}: {e}; run make -C runtime all first", host.display()))
}

pub(super) struct Fixture {
    pub(super) dir: Scratch,
    nonce: u128,
}

impl Fixture {
    pub(super) fn new() -> Self {
        Self { dir: Scratch::new("managed-service").unwrap(), nonce: 0 }
    }

    pub(super) fn path(&self, name: &str) -> PathBuf {
        self.dir.0.join(name)
    }

    pub(super) fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.path(name);
        fs::write(&path, text).unwrap();
        path
    }

    pub(super) fn nonce(&mut self) -> String {
        self.nonce += 1;
        format!("{:032x}", self.nonce)
    }

    pub(super) fn ledger(&self, store: &str) -> Vec<u8> {
        fs::read(self.path(store).join("control/ledger.ndjson")).unwrap()
    }

    pub(super) fn journal(&self, store: &str) -> Vec<u8> {
        fs::read(self.path(store).join("cell/journal.ndjson")).unwrap()
    }
}

pub(super) struct Daemon {
    child: Child,
    pub(super) agent: BufReader<UnixStream>,
    pub(super) operator: PathBuf,
    stderr: Arc<Mutex<String>>,
    next: u64,
}

/// Starts `agentlangd`; `Err` carries the startup error line and exit status.
pub(super) fn launch(f: &Fixture, cell: &str, store: &str, runtime: &str, extra: &[&str]) -> Result<Daemon, (Value, i32)> {
    launch_with_env(f, cell, store, runtime, extra, &[])
}

pub(super) fn launch_with_env(f: &Fixture, cell: &str, store: &str, runtime: &str, extra: &[&str], env: &[(&str, &str)])
    -> Result<Daemon, (Value, i32)>
{
    let (agent, theirs) = UnixStream::pair().unwrap();
    let fd = theirs.as_raw_fd();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_agentlangd"));
    cmd.args(["--cell", cell]).arg("--store").arg(f.path(store)).arg("--runtime-dir").arg(f.path(runtime))
        .args(["--agent-fd", &fd.to_string()]).args(extra)
        .env("AGENTLANG_HOST", host_binary()).env_remove("AGENTLANG_MANAGED_WIRE").envs(env.iter().copied())
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    unsafe {
        cmd.pre_exec(move || {
            if libc::fcntl(fd, libc::F_SETFD, 0) < 0 { return Err(std::io::Error::last_os_error()); }
            Ok(())
        });
    }
    let mut child = cmd.spawn().unwrap();
    drop(theirs);
    let stderr = Arc::new(Mutex::new(String::new()));
    {
        let mut pipe = child.stderr.take().unwrap();
        let stderr = Arc::clone(&stderr);
        thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = pipe.read(&mut buf) {
                if n == 0 { break; }
                let text = String::from_utf8_lossy(&buf[..n]).into_owned();
                eprint!("{text}");
                stderr.lock().unwrap().push_str(&text);
            }
        });
    }
    let (tx, rx) = mpsc::channel();
    let stdout = child.stdout.take().unwrap();
    thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(stdout).read_line(&mut line);
        let _ = tx.send(line);
    });
    let line = rx.recv_timeout(Duration::from_secs(120)).unwrap_or_default();
    if line.is_empty() {
        let status = child.wait().unwrap();
        thread::sleep(Duration::from_millis(50));
        let text = stderr.lock().unwrap().clone();
        let error = text.lines().rev().find_map(|l| serde_json::from_str::<Value>(l).ok()).unwrap_or(Value::Null);
        return Err((error, status.code().unwrap_or(-1)));
    }
    let ready: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(ready["ready"], true, "{ready}");
    assert_eq!(ready["pid"], child.id(), "{ready}");
    agent.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    Ok(Daemon {
        child,
        agent: BufReader::new(agent),
        operator: PathBuf::from(ready["operator_socket"].as_str().unwrap()),
        stderr,
        next: 0,
    })
}

pub(super) fn start(f: &Fixture, cell: &str, store: &str, runtime: &str, extra: &[&str]) -> Daemon {
    launch(f, cell, store, runtime, extra).unwrap_or_else(|(e, code)| panic!("agentlangd failed ({code}): {e}"))
}

pub(super) fn exchange(io: &mut BufReader<UnixStream>, id: &str, frame: &[u8]) -> Value {
    io.get_mut().write_all(frame).unwrap();
    let mut line = String::new();
    io.read_line(&mut line).unwrap();
    assert!(line.ends_with('\n'), "incomplete reply {line:?}");
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["v"], 2, "{reply}");
    assert_eq!(reply["id"], id, "{reply}");
    reply
}

pub(super) fn frame(id: &str, method: &str, params: &Value) -> Vec<u8> {
    let mut bytes = serde_json::to_vec(&json!({"v": 2, "id": id, "method": method, "params": params})).unwrap();
    bytes.push(b'\n');
    bytes
}

impl Daemon {
    pub(super) fn agent(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        let id = format!("a{}", self.next);
        exchange(&mut self.agent, &id, &frame(&id, method, &params))
    }

    pub(super) fn operator(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        let id = format!("o{}", self.next);
        exchange(&mut self.operator_stream(), &id, &frame(&id, method, &params))
    }

    pub(super) fn operator_stream(&self) -> BufReader<UnixStream> {
        let stream = UnixStream::connect(&self.operator).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
        BufReader::new(stream)
    }

    pub(super) fn ok(&mut self, method: &str, params: Value) -> Value {
        let reply = self.agent(method, params);
        assert_eq!(reply["ok"], true, "{method}: {reply}");
        reply["result"].clone()
    }

    pub(super) fn inspect(&mut self) -> Value {
        self.ok("inspect", json!({}))
    }

    pub(super) fn count(&mut self) -> i64 {
        self.ok("state", json!({"path": "count"}))["value"].as_i64().unwrap()
    }

    /// The patch text anchored at the current head, and its submit parameters.
    pub(super) fn proposal(&mut self, f: &mut Fixture, template: &str) -> Value {
        let head = self.inspect();
        let source = template.replace("{{ir_hash}}", head["ir_hash"].as_str().unwrap())
            .replace("{{type_hash:CounterState}}", head["state_type_hash"].as_str().unwrap());
        json!({"base_commit": head["commit_id"], "base_ir_hash": head["ir_hash"], "source": source, "nonce": f.nonce()})
    }

    pub(super) fn stop(mut self) {
        unsafe { libc::kill(self.child.id() as libc::pid_t, libc::SIGTERM) };
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success(), "agentlangd exit {status}: {}", self.stderr.lock().unwrap());
                return;
            }
            assert!(Instant::now() < deadline, "agentlangd did not stop on SIGTERM");
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            unsafe { libc::kill(self.child.id() as libc::pid_t, libc::SIGTERM) };
            let deadline = Instant::now() + Duration::from_secs(10);
            while self.child.try_wait().ok().flatten().is_none() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

pub(super) fn proposal_id(params: &Value, cell: &str) -> String {
    let p: SubmitParams = serde_json::from_value(params.clone()).unwrap();
    p.proposal_id(cell).to_string()
}

pub(super) fn error_code(reply: &Value) -> &str {
    assert_eq!(reply["ok"], false, "{reply}");
    reply["error"]["code"].as_str().unwrap()
}

pub(super) fn head(d: &mut Daemon) -> (Value, Value, Value, Value) {
    let i = d.inspect();
    (i["commit_id"].clone(), i["ir_hash"].clone(), i["granted"].clone(), i["state_type_hash"].clone())
}

pub(super) fn host_commit<'a>(journal: &'a [Value], note: &str) -> Option<&'a Value> {
    journal.iter().find(|r| r["type"] == "commit" && r["note"] == note)
}

pub(super) fn records(bytes: &[u8]) -> Vec<Value> {
    bytes.split(|b| *b == b'\n').filter(|l| !l.is_empty()).map(|l| serde_json::from_slice(l).unwrap()).collect()
}
