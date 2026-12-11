//! Confined managed build jobs (DESIGN.md §8.5.1, "Build and grants").
//!
//! The supervisor runs every verification and native build of untrusted source as one disposable
//! job inside a fixed, operator-selected bubblewrap profile:
//!
//! - separate user, mount, IPC, network and PID namespaces; PID namespace teardown kills every
//!   descendant, nested user namespaces are disabled, all capabilities are dropped and the
//!   environment is replaced by the supervisor's fixed one;
//! - the toolchain roots, the job runner and the worker are bound read-only; the only writable
//!   location is a private, size-limited tmpfs at `/job`, gone when the job ends; no store,
//!   runtime directory, home or operator descriptor is ever bound or inherited;
//! - each process inherits an address-space ceiling and the whole job a wall deadline
//!   (1 GiB and 10 s in the legacy profile).
//!
//! Inside the sandbox [`job_main`] runs the worker and returns its bounded reply and the verified
//! bundle over stdout. The supervisor publishes that bundle into private transient staging
//! by temporary directory + `rename`, only after the job succeeded completely. A
//! missing namespace, tool or profile refuses the job (`isolation_unavailable`); there is no
//! unconfined fallback.
//!
//! [`run_wire3`] runs the private wire 3 job in the same sandbox: the runner hands the sandbox's
//! stdin/stdout to `zorn-build-worker --wire3` as its bidirectional job channel, the supervisor
//! negotiates `[3]`, opens exactly one job, streams the inputs in bounded chunks and downloads the
//! one qualified native binary. Wire 3 has no fixed program-size policy; the profile's finite
//! budgets (scratch, address space, wall deadline, reply frame) are the limits. [`probe_wire3`]
//! confirms worker support at startup. Neither path downgrades to the other.

use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{DirBuilderExt, FileExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, ExitCode, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::managed_transfer::{Artifact, Call, Client, Kind, MoveError, TransferId, receive_file, send_file};
use crate::managed_wire::{Hash, RESPONSE_FRAME_LIMIT, RpcError, SOURCE_LIMIT, WireError, encode_frame};
use crate::output::{EXIT_DIAGNOSTICS, EXIT_REFUSED, EXIT_TARGET, Failure};
use crate::reuse_store::{Store, rename_noreplace};

/// Job limits. [`Limits::default`] is the legacy §8.5.1 profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// `RLIMIT_AS` of every process of the job.
    pub address_space: u64,
    /// Size of the job's only writable filesystem; also its `RLIMIT_FSIZE`.
    pub scratch: u64,
    /// Bytes of the worker's reply (facts and diagnostics).
    pub reply: usize,
    /// Wall deadline from cache lookup or sandbox spawn to the reaped sandbox.
    pub wall: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { address_space: 1 << 30, scratch: 64 << 20, reply: 8 << 20, wall: Duration::from_secs(10) }
    }
}

/// The fixed launcher, toolchain and environment of managed builds. Paths are absolute and refer
/// to the same location inside and outside the sandbox.
#[derive(Debug, Clone)]
pub struct Profile {
    /// The bubblewrap executable.
    pub bwrap: PathBuf,
    /// `zorn-build-job`, the in-sandbox runner ([`job_main`]).
    pub runner: PathBuf,
    /// `zorn-build-worker`.
    pub worker: PathBuf,
    /// Directory trees bound read-only, such as `/usr`.
    pub roots: Vec<PathBuf>,
    /// Symlinks created in the sandbox root, `(link, target)`, such as `/lib -> usr/lib`.
    pub links: Vec<(PathBuf, PathBuf)>,
    /// `PATH` of the job: where the worker finds the qualification tools.
    pub path: Vec<PathBuf>,
    /// The C compiler, `CC` of the job.
    pub cc: PathBuf,
    pub limits: Limits,
}

/// Tools the worker runs besides the compiler; each must exist on the profile's `PATH`.
pub const QUALIFICATION_TOOLS: [&str; 2] = ["nm", "objdump"];

const IN_RUNNER: &str = "/run/zorn/job";
const IN_WORKER: &str = "/run/zorn/worker";
const JOB_ROOT: &str = "/job";
const JOB_WORK: &str = "/job/work";
const JOB_TMP: &str = "/job/tmp";
const BUNDLE: &str = "candidate.zornbundle";
const MAGIC: &[u8; 8] = b"ZRJOB1\n\0";
const STDERR_LIMIT: usize = 64 << 10;
/// Frame headers of the runner's stream besides reply and bundle bytes.
const FRAME_OVERHEAD: u64 = 64 << 10;
const MAX_BUNDLE_FILES: usize = 64;

impl Profile {
    /// The system toolchain under `/usr`: `/usr/bin/cc`, `PATH=/usr/bin`, and the top-level
    /// `/bin`, `/sbin`, `/lib`, `/lib64` entries mirrored (symlinks as symlinks, directories bound
    /// read-only).
    pub fn system(bwrap: impl Into<PathBuf>, runner: impl Into<PathBuf>, worker: impl Into<PathBuf>) -> Profile {
        let mut roots = vec![PathBuf::from("/usr")];
        let mut links = Vec::new();
        for top in ["/bin", "/sbin", "/lib", "/lib64"] {
            let top = Path::new(top);
            match fs::symlink_metadata(top) {
                Ok(m) if m.file_type().is_symlink() => {
                    if let Ok(target) = fs::read_link(top) { links.push((top.to_owned(), target)); }
                }
                Ok(m) if m.is_dir() => roots.push(top.to_owned()),
                _ => {}
            }
        }
        roots.extend(symlink_target_roots(&roots));
        Profile {
            bwrap: bwrap.into(), runner: runner.into(), worker: worker.into(), roots, links,
            path: vec![PathBuf::from("/usr/bin")], cc: PathBuf::from("/usr/bin/cc"), limits: Limits::default(),
        }
    }

    /// Checks the profile before anything runs. `excluded` lists trees no bind may contain or lie
    /// in: the store, the runtime directory, the operator's home.
    pub fn validate(&self, excluded: &[&Path]) -> Result<(), Failure> {
        self.validate_for_wire(excluded, false)
    }

    pub(crate) fn validate_for_wire(&self, excluded: &[&Path], wire3: bool) -> Result<(), Failure> {
        let refuse = |what: &str, path: &Path| Err(unavailable(format!("managed build profile: {what}"), json!({"path": path})));
        let absolute = |path: &Path| path.is_absolute()
            && !path.components().any(|c| matches!(c, Component::ParentDir));
        for (what, exe) in [("bubblewrap", &self.bwrap), ("job runner", &self.runner), ("worker", &self.worker)] {
            if !is_executable(exe) { return refuse(&format!("{what} is not an absolute executable file"), exe); }
        }
        let default = Limits::default();
        let l = &self.limits;
        if l.address_space == 0 || l.scratch == 0 || l.reply == 0 || l.wall.is_zero()
            || l.reply > default.reply || Instant::now().checked_add(l.wall).is_none()
            || (!wire3 && (l.address_space > default.address_space || l.scratch > default.scratch || l.wall > default.wall)) {
            return Err(unavailable("invalid managed build budgets for the selected wire version",
                json!({"limits": format!("{l:?}")})));
        }
        if self.roots.is_empty() { return refuse("no read-only toolchain root", Path::new("")); }
        let excluded: Vec<_> = excluded.iter().map(|p| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())).collect();
        let reserved = [Path::new("/proc"), Path::new("/dev"), Path::new("/run"), Path::new(JOB_ROOT)];
        for root in &self.roots {
            let Ok(canon) = fs::canonicalize(root) else { return refuse("cannot resolve toolchain root", root); };
            if !absolute(root) || canon.parent().is_none() || !canon.is_dir() {
                return refuse("toolchain root is not an absolute directory below /", root);
            }
            if reserved.iter().any(|r| [root.as_path(), &canon].iter().any(|p| p.starts_with(r) || r.starts_with(p))) {
                return refuse("toolchain root overlaps a sandbox-reserved path", root);
            }
            if excluded.iter().any(|ex| canon.starts_with(ex) || ex.starts_with(&canon)) {
                return refuse("toolchain root overlaps a private operator path", root);
            }
        }
        for (link, _) in &self.links {
            if !link.is_absolute() || link.parent() != Some(Path::new("/")) {
                return refuse("sandbox symlink must be a top-level absolute path", link);
            }
        }
        let bound = |p: &Path| self.roots.iter().any(|r| p.starts_with(r));
        if !absolute(&self.cc) || !bound(&self.cc) || !is_executable(&self.cc)
            || !self.cc.to_str().is_some_and(|s| !s.chars().any(char::is_whitespace)) {
            return refuse("C compiler is not a single executable inside a toolchain root", &self.cc);
        }
        for dir in &self.path {
            if !absolute(dir) || !bound(dir) || dir.as_os_str().as_bytes().contains(&b':') {
                return refuse("invalid PATH entry inside the toolchain profile", dir);
            }
        }
        for tool in QUALIFICATION_TOOLS {
            if !self.path.iter().any(|d| is_executable(&d.join(tool))) {
                return Err(unavailable(format!("qualification tool {tool} is not on the managed build PATH"),
                    json!({"tool": tool, "path": self.path})));
            }
        }
        Ok(())
    }

    fn bwrap_args(&self, wire3: bool, native_limit: u64) -> Vec<std::ffi::OsString> {
        let mut a: Vec<std::ffi::OsString> = Vec::new();
        let mut push = |items: &[&std::ffi::OsStr]| a.extend(items.iter().map(|s| s.to_os_string()));
        let s = |x: &'static str| std::ffi::OsStr::new(x);
        push(&[s("--unshare-all"), s("--unshare-user"), s("--disable-userns"), s("--die-with-parent"),
            s("--new-session"), s("--cap-drop"), s("ALL"), s("--clearenv")]);
        let path = std::env::join_paths(&self.path).expect("validated managed PATH");
        for (k, v) in [("PATH", path.as_os_str()), ("CC", self.cc.as_os_str()), ("TMPDIR", s(JOB_TMP)),
            ("HOME", s(JOB_WORK)), ("LC_ALL", s("C")), ("LANG", s("C")),
            ("ZORN_CACHE", s(if native_limit != 0 { "on" } else { "off" }))] {
            push(&[s("--setenv"), s(k), v]);
        }
        if native_limit != 0 {
            let limit = native_limit.to_string();
            push(&[s("--setenv"), s("XDG_CACHE_HOME"), s("/job/work/.cache"),
                s("--setenv"), s("ZORN_MANAGED_NATIVE_LIMIT"), std::ffi::OsStr::new(&limit)]);
        }
        #[cfg(feature = "bench-managed")]
        push(&[s("--setenv"), s("ZORN_NATIVE_TIMINGS"), s("/job/work/native-timings.json")]);
        if std::env::var("ZORN_PHASE_TRACE").as_deref() == Ok("1") {
            push(&[s("--setenv"), s("ZORN_PHASE_TRACE"), s("1")]);
        }
        for root in &self.roots { push(&[s("--ro-bind"), root.as_os_str(), root.as_os_str()]); }
        for (link, target) in &self.links { push(&[s("--symlink"), target.as_os_str(), link.as_os_str()]); }
        push(&[s("--ro-bind"), self.runner.as_os_str(), s(IN_RUNNER), s("--ro-bind"), self.worker.as_os_str(), s(IN_WORKER)]);
        let size = self.limits.scratch.to_string();
        push(&[s("--proc"), s("/proc"), s("--dev"), s("/dev"), s("--size"), std::ffi::OsStr::new(&size), s("--tmpfs"), s(JOB_ROOT),
            s("--dir"), s(JOB_WORK), s("--dir"), s(JOB_TMP), s("--remount-ro"), s("/proc"), s("--remount-ro"), s("/dev"),
            s("--remount-ro"), s("/"),
            s("--chdir"), s(JOB_WORK), s(IN_RUNNER)]);
        if wire3 { push(&[s("--wire3")]); }
        push(&[s(IN_WORKER)]);
        a.push(self.limits.reply.to_string().into());
        a
    }
}

fn is_executable(path: &Path) -> bool {
    path.is_absolute() && fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Parents of absolute symlink targets on the way to the tools a build runs,
/// when `/usr` does not already cover them. Fedora's `/usr/bin/ld` points
/// through `/etc/alternatives`, so the sandbox otherwise has no linker
/// (`collect2: fatal error: cannot find 'ld'`). Bind the exact directories,
/// never all of `/etc`.
fn symlink_target_roots(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut extra = Vec::new();
    let mut pending: Vec<PathBuf> = ["cc", "ld", "as", "nm", "objdump"]
        .iter().map(|name| Path::new("/usr/bin").join(name)).collect();
    for _ in 0..16 {
        let Some(path) = pending.pop() else { break };
        let Ok(target) = fs::read_link(&path) else { continue };
        let target = if target.is_absolute() { target } else if let Some(parent) = path.parent() {
            parent.join(target)
        } else { continue };
        if !roots.iter().any(|root| target.starts_with(root)) {
            if let Some(parent) = target.parent().filter(|p| p.is_dir()) {
                if !extra.iter().any(|seen: &PathBuf| seen == parent) { extra.push(parent.to_owned()); }
            }
        }
        pending.push(target);
    }
    extra.sort();
    extra
}

fn unavailable(message: impl Into<String>, details: Value) -> Failure {
    reason(Failure::new(EXIT_DIAGNOSTICS, "E_CC_FAILED", message, details), "isolation_unavailable")
}

fn limit(which: &str, message: impl Into<String>, details: Value) -> Failure {
    reason(Failure::new(EXIT_DIAGNOSTICS, "E_CC_FAILED", message, details), "build_limit").with_detail("limit", which.into())
}

fn reason(f: Failure, reason: &str) -> Failure { f.with_detail("reason", reason.into()) }

/// What the worker verifies, and builds when the job publishes. Base text and grants come from
/// the supervisor's own host, never from client metadata.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Job {
    Seed { source: String, granted: Vec<String> },
    Patch { base_source: String, base_ir_hash: Hash, granted: Vec<String>, source: String },
}

/// A completed job.
#[derive(Debug, Clone)]
pub struct Built {
    /// The worker's checked facts: `cell`, `ir_hash`, `state_type_hash`, `added_caps`.
    pub facts: Value,
    /// Compiler diagnostics (warnings) of the checked program.
    pub diagnostics: Vec<Value>,
    /// The published bundle directory, when the job built one.
    pub bundle: Option<PathBuf>,
}

/// A refused job: the structured error and any compiler diagnostics it retains.
#[derive(Debug, Clone)]
pub struct Rejected {
    pub failure: Failure,
    pub diagnostics: Vec<Value>,
}

impl From<Failure> for Rejected {
    fn from(failure: Failure) -> Self { Rejected { failure, diagnostics: Vec::new() } }
}

/// Runs one confined job. With `publish`, the worker builds and the verified bundle is published
/// at that path, which must not exist yet; without it, verification only (no native tool runs).
/// Nothing is published unless the whole job succeeded, and no process of the job survives.
pub fn run(profile: &Profile, job: &Job, publish: Option<&Path>, excluded: &[&Path]) -> Result<Built, Rejected> {
    run_cached(profile, job, publish, excluded, None)
}

/// Run a job with an optional operator-owned verified-base cache.
pub fn run_cached(profile: &Profile, job: &Job, publish: Option<&Path>, excluded: &[&Path], cache: Option<&Store>)
    -> Result<Built, Rejected>
{
    profile.validate(excluded)?;
    if let Some(dest) = publish && fs::symlink_metadata(dest).is_ok() {
        return Err(Failure::new(EXIT_TARGET, "E_IO", "bundle destination already exists", json!({"path": dest})).into());
    }
    let deadline = Instant::now() + profile.limits.wall;
    #[derive(Serialize)]
    struct Request<'a> {
        #[serde(flatten)]
        job: &'a Job,
        build: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        reuse: Option<&'a str>,
        cache_limit: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        native_reuse: Option<&'a str>,
        native_limit: u64,
    }
    let cache_limit = if cache.is_some() {
        (profile.limits.scratch / 8).min(profile.limits.address_space / 16).min((RESPONSE_FRAME_LIMIT / 8) as u64)
    } else { 0 };
    let reuse = match job {
        Job::Patch { base_ir_hash, .. } => cache.and_then(|s| read_cache(profile, s, base_ir_hash.as_str(), cache_limit, deadline))
            .map(|p| crate::managed_transfer::base64_encode(&p)),
        _ => None,
    };
    let native_limit = if publish.is_some() { cache_limit } else { 0 };
    let native_reuse = cache.filter(|_| native_limit != 0)
        .and_then(|s| read_cache(profile, s, "native", native_limit, deadline))
        .map(|p| crate::managed_transfer::base64_encode(&p));
    let request = |reuse, native_reuse| encode_frame(&Request { job, build: publish.is_some(), reuse, cache_limit,
        native_reuse, native_limit }, RESPONSE_FRAME_LIMIT);
    let request = request(reuse.as_deref(), native_reuse.as_deref())
        .or_else(|_| request(reuse.as_deref(), None))
        .or_else(|_| request(None, None))
        .map_err(|_| limit("request", "worker request exceeds its limit", json!({"bytes": RESPONSE_FRAME_LIMIT})))?;
    let out = spawn_and_wait(profile, request, deadline, native_limit)?;
    let frame = parse_stream(&out, profile.limits)?;
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Reply {
        ok: bool,
        result: Option<Value>,
        error: Option<RpcError>,
        diagnostics: Vec<Value>,
    }
    let Reply { ok, result, error, diagnostics } = serde_json::from_slice(frame.reply)
        .map_err(|e| unavailable("invalid worker reply", json!({"cause": e.to_string()})))?;
    let facts = match (ok, frame.status, result, error) {
        (true, 0, Some(facts), None) if valid_facts(&facts) => facts,
        (false, exit @ (EXIT_DIAGNOSTICS | EXIT_TARGET | EXIT_REFUSED), None, Some(e)) if frame.files.is_empty() => {
            return Err(Rejected { failure: Failure::new(exit, e.code, e.message, Value::Object(e.details)), diagnostics });
        }
        _ => return Err(unavailable("worker status or payload contradicts its reply", json!({"status": frame.status})).into()),
    };
    #[cfg(feature = "bench-managed")]
    report_reuse(&String::from_utf8_lossy(&out.stderr));
    let bundle = match publish {
        None if frame.files.is_empty() => None,
        None => return Err(unavailable("verify-only job returned an artifact", json!({})).into()),
        Some(dest) => Some(publish_bundle(dest, &frame.files, &facts, job)?),
    };
    if let Some(cache) = cache {
        for (hash, pack) in &frame.caches {
            let is_base = matches!(job, Job::Patch { base_ir_hash, .. } if base_ir_hash.as_str() == *hash);
            if is_base || facts["ir_hash"].as_str() == Some(*hash) {
                publish_cache(profile, cache, hash, pack, cache_limit, deadline);
            } else if *hash == "native" && native_limit != 0 {
                publish_cache(profile, cache, hash, pack, native_limit, deadline);
            }
        }
    }
    Ok(Built { facts, diagnostics, bundle })
}

fn valid_facts(facts: &Value) -> bool {
    let hash = |key| facts[key].as_str().is_some_and(|s| s.parse::<Hash>().is_ok());
    facts["cell"].as_str().is_some_and(|s| !s.is_empty()) && hash("ir_hash") && hash("state_type_hash")
        && facts["added_caps"].as_array().is_some_and(|caps| caps.iter().all(Value::is_string) && caps.windows(2)
            .all(|p| p[0].as_str() < p[1].as_str()))
}

struct Output {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    status: ExitStatus,
}

// Workers have no operator descriptors. Forward only complete timing records from their bounded stderr.
fn forward_phase_trace(bytes: Vec<u8>) -> Vec<u8> {
    if std::env::var("ZORN_PHASE_TRACE").as_deref() != Ok("1") { return bytes; }
    let mut rest = Vec::with_capacity(bytes.len());
    for line in bytes.split_inclusive(|b| *b == b'\n') {
        let record = line.strip_prefix(b"ZORN_PHASE ").filter(|_| line.ends_with(b"\n"));
        if record.is_some_and(|r| serde_json::from_slice::<Value>(r).is_ok()) {
            let _ = io::stderr().lock().write_all(line);
        } else {
            rest.extend_from_slice(line);
        }
    }
    rest
}

/// Keeps at most `limit` bytes. Stdout overflow stops reading and marks the job for termination;
/// stderr overflow discards further data but keeps draining so diagnostics cannot stall the job.
fn reader(mut src: impl Read + Send + 'static, limit: u64, over: Option<Arc<AtomicBool>>) -> JoinHandle<io::Result<Vec<u8>>> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        (&mut src).take(limit + 1).read_to_end(&mut buf)?;
        if buf.len() as u64 > limit {
            buf.truncate(limit as usize);
            match over {
                Some(flag) => flag.store(true, Ordering::SeqCst),
                None => { io::copy(&mut src, &mut io::sink())?; }
            }
        }
        Ok(buf)
    })
}

#[cfg(feature = "bench-managed")]
fn report_reuse(stderr: &str) {
    for line in stderr.lines().filter(|line| line.starts_with("zorn_reuse ") || line.starts_with("zorn_native ")) { eprintln!("{line}"); }
}

/// Validate within a quarter of the remaining wall budget; cold fallback keeps the
/// original job deadline and may time out after a slow cache lookup.
fn read_cache(profile: &Profile, cache: &Store, hash: &str, limit: u64, deadline: Instant) -> Option<Vec<u8>> {
    if limit == 0 { return None; }
    let now = Instant::now();
    let cutoff = now + deadline.saturating_duration_since(now) / 4;
    if cutoff <= now { return None; }
    let limits = profile.limits;
    let root = cache.root_handle().ok()?;
    let mut cmd = Command::new(&profile.runner);
    cmd.env_clear().arg("--cache-read").arg("/proc/self/fd/0/.").arg(hash).arg(limit.to_string())
        .stdin(Stdio::from(root)).stdout(Stdio::piped()).stderr(Stdio::null());
    // SAFETY: the same descriptor and resource ceilings as the build job.
    unsafe { cmd.pre_exec(move || confine_child(&limits)); }
    let mut child = cmd.spawn().ok()?;
    let over = Arc::new(AtomicBool::new(false));
    let output = reader(child.stdout.take().expect("piped"), limit, Some(over.clone()));
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < cutoff && !over.load(Ordering::SeqCst) =>
                std::thread::sleep(Duration::from_millis(5)),
            _ => break kill(&mut child),
        }
    };
    let bytes = output.join().ok()?.ok()?;
    (status.success() && !over.load(Ordering::SeqCst) && !bytes.is_empty()).then_some(bytes)
}

/// Publish only a completed job's bounded output, outside the sandbox.
fn publish_cache(profile: &Profile, cache: &Store, hash: &str, bytes: &[u8], limit: u64, deadline: Instant) {
    if bytes.len() as u64 > limit || Instant::now() >= deadline { return; }
    let Some(file) = memory_file() else { return };
    if file.write_all_at(bytes, 0).is_err() { return; }
    let limits = profile.limits;
    let now = Instant::now();
    let cutoff = deadline.min(now + limits.wall / 4);
    if cutoff <= now { return; }
    let Ok(root) = cache.root_handle() else { return };
    let mut cmd = Command::new(&profile.runner);
    cmd.env_clear().arg("--cache-publish").arg("/proc/self/fd/1/.").arg(hash).arg(limit.to_string())
        .stdin(Stdio::from(file)).stdout(Stdio::from(root)).stderr(Stdio::null());
    // SAFETY: the same descriptor and resource ceilings as the build job.
    unsafe { cmd.pre_exec(move || confine_child(&limits)); }
    let Ok(mut child) = cmd.spawn() else { return };
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) if Instant::now() < cutoff => std::thread::sleep(Duration::from_millis(5)),
            _ => { kill(&mut child); return; }
        }
    }
}

fn spawn_and_wait(profile: &Profile, request: Vec<u8>, deadline: Instant, native_limit: u64) -> Result<Output, Rejected> {
    let limits = profile.limits;
    let mut cmd = Command::new(&profile.bwrap);
    cmd.env_clear().args(profile.bwrap_args(false, native_limit)).current_dir("/")
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // SAFETY: only async-signal-safe calls run between fork and exec.
    unsafe { cmd.pre_exec(move || confine_child(&limits)); }
    if Instant::now() >= deadline { return Err(wall_limit(limits.wall).into()); }
    let mut child = cmd.spawn().map_err(|e| unavailable(format!("cannot start bubblewrap: {e}"), json!({"path": profile.bwrap})))?;
    let mut stdin = child.stdin.take().expect("piped");
    let writer = std::thread::spawn(move || { let _ = stdin.write_all(&request); });
    let over = Arc::new(AtomicBool::new(false));
    let stream_limit = limits.reply as u64 + limits.scratch + FRAME_OVERHEAD;
    let out = reader(child.stdout.take().expect("piped"), stream_limit, Some(over.clone()));
    let err = reader(child.stderr.take().expect("piped"), STDERR_LIMIT as u64, None);
    let mut breach = None;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(e) => { breach = Some(unavailable(format!("cannot wait for the build job: {e}"), json!({}))); break kill(&mut child); }
        }
        if over.load(Ordering::SeqCst) {
            breach = Some(limit("output", "build job output exceeds its limit", json!({"bytes": stream_limit})));
            break kill(&mut child);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            breach = Some(limit("wall", "build job exceeded its wall deadline", json!({"ms": limits.wall.as_millis() as u64})));
            break kill(&mut child);
        }
        std::thread::sleep(remaining.min(Duration::from_millis(5)));
    };
    // Bubblewrap binds the PID namespace's lifetime to its own and owns no extra pipe ends.
    let _ = writer.join();
    let join = |r: JoinHandle<io::Result<Vec<u8>>>| r.join().map_err(|_| io::Error::other("job pipe reader panicked"))?;
    let stdout = join(out);
    let stderr = join(err).map(forward_phase_trace);
    if over.load(Ordering::SeqCst) && breach.is_none() {
        breach = Some(limit("output", "build job output exceeds its limit", json!({"bytes": stream_limit})));
    }
    match breach {
        Some(b) => Err(b.into()),
        None => {
            let pipe = |e| unavailable(format!("cannot read build job output: {e}"), json!({}));
            Ok(Output { stdout: stdout.map_err(pipe)?, stderr: stderr.map_err(pipe)?, status })
        }
    }
}

fn kill(child: &mut Child) -> ExitStatus {
    // Bubblewrap's PID-1 child dies with it (--die-with-parent), which tears down the namespace.
    let _ = child.kill();
    child.wait().unwrap_or_else(|_| ExitStatus::from_raw(9))
}

/// Runs in the forked child before `exec`: sets the job's resource ceilings and makes sure no
/// descriptor besides stdio survives into bubblewrap (an inherited agent, operator or host
/// control descriptor has no `FD_CLOEXEC`).
fn confine_child(limits: &Limits) -> io::Result<()> {
    let set = |resource, value: u64| {
        let lim = libc::rlimit { rlim_cur: value as libc::rlim_t, rlim_max: value as libc::rlim_t };
        // SAFETY: plain system call with a valid pointer.
        if unsafe { libc::setrlimit(resource, &lim) } != 0 { return Err(io::Error::last_os_error()); }
        Ok(())
    };
    set(libc::RLIMIT_AS, limits.address_space)?;
    set(libc::RLIMIT_FSIZE, limits.scratch)?;
    set(libc::RLIMIT_CORE, 0)?;
    // SAFETY: close_range only changes descriptor flags, including descriptors above RLIMIT_NOFILE.
    if unsafe { libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, libc::CLOSE_RANGE_CLOEXEC) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

struct Frame<'a> {
    status: u8,
    reply: &'a [u8],
    files: Vec<(&'a str, &'a [u8])>,
    caches: Vec<(&'a str, &'a [u8])>,
}

struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.0.len() < n { return None; }
        let (head, tail) = self.0.split_at(n);
        self.0 = tail;
        Some(head)
    }
    fn u32(&mut self) -> Option<u32> { self.take(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())) }
    fn u64(&mut self) -> Option<u64> { self.take(8).map(|b| u64::from_le_bytes(b.try_into().unwrap())) }
    fn bytes(&mut self) -> Option<&'a [u8]> { let n = usize::try_from(self.u64()?).ok()?; self.take(n) }
}

fn parse_stream(out: &Output, limits: Limits) -> Result<Frame<'_>, Rejected> {
    let stderr = String::from_utf8_lossy(&out.stderr);
    let broken = |why: &str| unavailable(format!("build sandbox failed: {why}"),
        json!({"status": out.status.code(), "signal": out.status.signal(), "stderr": stderr}));
    let mut c = Cursor(&out.stdout);
    if c.take(MAGIC.len()) != Some(MAGIC.as_slice()) { return Err(broken("the job runner never started").into()); }
    let mut frame = Frame { status: 0, reply: &[], files: Vec::new(), caches: Vec::new() };
    let mut have_reply = false;
    let mut artifact_bytes = 0u64;
    loop {
        match c.take(1).map(|t| t[0]) {
            Some(b'R') if !have_reply => {
                frame.status = c.u32().and_then(|code| u8::try_from(code).ok())
                    .ok_or_else(|| broken("invalid worker status"))?;
                frame.reply = c.bytes().ok_or_else(|| broken("truncated reply"))?;
                if frame.reply.len() > limits.reply {
                    return Err(limit("reply", "worker reply exceeds its limit", json!({"bytes": limits.reply})).into());
                }
                have_reply = true;
            }
            Some(b'F') if have_reply => {
                let name = c.bytes().ok_or_else(|| broken("truncated artifact"))?;
                let name = std::str::from_utf8(name).ok().filter(|n| valid_name(n)).ok_or_else(|| broken("invalid artifact name"))?;
                if frame.files.len() >= MAX_BUNDLE_FILES || frame.files.iter().any(|&(n, _)| n == name) {
                    return Err(broken("invalid artifact set").into());
                }
                let bytes = c.bytes().ok_or_else(|| broken("truncated artifact"))?;
                artifact_bytes += bytes.len() as u64;
                if artifact_bytes > limits.scratch {
                    return Err(limit("scratch", "returned bundle exceeds the scratch limit", json!({"bytes": limits.scratch})).into());
                }
                frame.files.push((name, bytes));
            }
            Some(b'C') if have_reply => {
                let name = c.bytes().ok_or_else(|| broken("truncated cache record"))?;
                let hash = std::str::from_utf8(name).map_err(|_| broken("invalid cache record"))?;
                let bytes = c.bytes().ok_or_else(|| broken("truncated cache record"))?;
                if frame.caches.len() < 3 && bytes.len() as u64 <= (limits.scratch / 8).min((RESPONSE_FRAME_LIMIT / 8) as u64) {
                    frame.caches.push((hash, bytes));
                }
            }
            Some(b'X') => {
                let e: Value = c.bytes().and_then(|b| serde_json::from_slice(b).ok()).ok_or_else(|| broken("malformed runner error"))?;
                if !c.0.is_empty() || !out.status.success() { return Err(broken("trailing runner output").into()); }
                let which = e["limit"].as_str().unwrap_or("job");
                let message = e["message"].as_str().unwrap_or("build job failed").to_string();
                let details = e["details"].clone();
                return Err(match e["reason"].as_str() {
                    Some("build_limit") => limit(which, message, details),
                    _ => unavailable(message, details),
                }.into());
            }
            Some(b'E') if have_reply && c.0.is_empty() => break,
            _ => return Err(broken("malformed job stream").into()),
        }
    }
    if !out.status.success() { return Err(broken("the job runner failed").into()); }
    Ok(frame)
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 255 && !name.starts_with('.')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

static PARTIAL: AtomicU64 = AtomicU64::new(0);

/// Check the exact bundle set and its lineage before writing to the private staging area.
fn publish_bundle(dest: &Path, files: &[(&str, &[u8])], facts: &Value, job: &Job) -> Result<PathBuf, Rejected> {
    let get = |name| files.iter().find(|&&(n, _)| n == name).map(|&(_, b)| b);
    let invalid = |message| unavailable(message, json!({}));
    let manifest = zorn_ir::parse_manifest(get("manifest.json").ok_or_else(|| invalid("returned bundle has no manifest"))?)
        .map_err(|e| unavailable("returned bundle has an invalid manifest", json!({"cause": e})))?;
    if !manifest.binary.as_deref().and_then(get).is_some_and(|b| b.starts_with(b"\x7fELF")) {
        return Err(invalid("returned bundle lacks its native binary").into());
    }
    let (base, granted) = match job {
        Job::Seed { granted, .. } => (None, granted),
        Job::Patch { base_ir_hash, granted, .. } => (Some(base_ir_hash.as_str()), granted),
    };
    let delta = manifest.caps.iter().filter(|cap| !granted.contains(cap)).map(String::as_str);
    if manifest.cell_name != facts["cell"] || manifest.ir_hash != facts["ir_hash"]
        || manifest.state_type_hash != facts["state_type_hash"] || manifest.base_ir_hash.as_deref() != base
        || !facts["added_caps"].as_array().is_some_and(|caps| delta.map(Some).eq(caps.iter().map(Value::as_str))) {
        return Err(invalid("returned bundle does not match the checked program").into());
    }
    let digest = |bytes: &[u8]| format!("{:x}", Sha256::digest(bytes));
    if files.len() != 6
        || get("ir.json").is_none_or(|b| digest(b) != manifest.ir_hash)
        || get("generated.c").is_none_or(|b| Some(digest(b)) != manifest.bundle_hash)
        || get("zorn_rt.h").is_none_or(|b| b.is_empty())
        || get("source.zorn").is_none_or(|b| b.is_empty() || b.len() > SOURCE_LIMIT || b.contains(&0) || std::str::from_utf8(b).is_err()) {
        return Err(invalid("returned bundle files are missing or inconsistent").into());
    }
    let parent = dest.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let name = dest.file_name().ok_or_else(|| Failure::new(EXIT_TARGET, "E_IO", "invalid bundle destination", json!({"path": dest})))?;
    let tmp = parent.join(format!(".{}.partial-{}-{}", name.to_string_lossy(), std::process::id(), PARTIAL.fetch_add(1, Ordering::Relaxed)));
    let io = |path: &Path, action: &str, e: io::Error| Rejected::from(Failure::io(path, action, &e));
    fs::DirBuilder::new().mode(0o700).create(&tmp).map_err(|e| io(&tmp, "create", e))?;
    let result = (|| {
        for (file, bytes) in files {
            let path = tmp.join(file);
            let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path).map_err(|e| io(&path, "create", e))?;
            f.write_all(bytes).and_then(|_| f.sync_all()).map_err(|e| io(&path, "write", e))?;
        }
        fs::File::open(&tmp).and_then(|d| d.sync_all()).map_err(|e| io(&tmp, "sync", e))?;
        // This is transient staging, not a durable generation. Rename is the last fallible step.
        rename_noreplace(&tmp, dest).map_err(|e| io(dest, "publish", e))
    })();
    if let Err(e) = result {
        let _ = fs::remove_dir_all(&tmp);
        return Err(e);
    }
    Ok(dest.to_path_buf())
}


// ---------------------------------------------------------------------------------------------
// Inside the sandbox.

/// Entry point of `zorn-build-job`, which the supervisor runs as the sandbox's command:
/// `zorn-build-job WORKER REPLY_LIMIT`. Stdin passes through to the worker; stdout carries
/// the magic, then `R` (status, reply), one `F` (name, bytes) per bundle file and `E`, or an `X`
/// error record. All lengths are little-endian; byte strings carry a `u64` length.
pub fn job_main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let [flag, root, hash, limit] = args.as_slice() && flag == "--cache-read" {
        let pack = hash.to_str().zip(limit.to_str().and_then(|s| s.parse().ok())).and_then(|(hash, limit)| {
            if hash == "native" { zorn_codegen_c::native_cache::snapshot(Path::new(root), limit) }
            else { Store::at(Path::new(root))?.load_pack(hash, limit) }
        });
        return match pack {
            Some(bytes) if io::stdout().write_all(&bytes).is_ok() => ExitCode::SUCCESS,
            _ => ExitCode::FAILURE,
        };
    }
    if let [flag, root, hash, limit] = args.as_slice() && flag == "--cache-publish" {
        let publish = || -> Option<()> {
            let (hash, limit) = hash.to_str().zip(limit.to_str()?.parse::<u64>().ok())?;
            let mut bytes = Vec::new();
            io::stdin().take(limit.saturating_add(1)).read_to_end(&mut bytes).ok()?;
            if bytes.len() as u64 > limit { return None; }
            if hash == "native" {
                zorn_codegen_c::native_cache::restore_snapshot(Path::new(root), &bytes, limit);
            } else {
                Store::at(Path::new(root))?.publish_pack(hash.parse::<Hash>().ok()?.as_str(), &bytes);
            }
            Some(())
        };
        return if publish().is_some() { ExitCode::SUCCESS } else { ExitCode::FAILURE };
    }
    if args.first().is_some_and(|a| a == "--wire3") { return wire3_runner(&args[1..]); }
    let mut out = io::stdout().lock();
    if out.write_all(MAGIC).and_then(|_| out.flush()).is_err() { return ExitCode::FAILURE; }
    let parsed = match args.as_slice() {
        [worker, reply] => reply.to_str().and_then(|r| r.parse::<usize>().ok()).map(|r| (PathBuf::from(worker), r)),
        _ => None,
    };
    let Some((worker, reply_limit)) = parsed else {
        return emit_error(&mut out, "isolation_unavailable", "job", "job runner usage: WORKER REPLY_LIMIT", json!({}));
    };
    match runner(&mut out, &worker, reply_limit) {
        Ok(()) => ExitCode::SUCCESS,
        Err((r, which, message, details)) => emit_error(&mut out, r, which, &message, details),
    }
}

type RunnerError = (&'static str, &'static str, String, Value);

fn emit_error(out: &mut impl Write, reason: &str, which: &str, message: &str, details: Value) -> ExitCode {
    let body = serde_json::to_vec(&json!({"reason": reason, "limit": which, "message": message, "details": details})).unwrap_or_default();
    let ok = out.write_all(b"X").and_then(|_| out.write_all(&(body.len() as u64).to_le_bytes()))
        .and_then(|_| out.write_all(&body)).and_then(|_| out.flush());
    if ok.is_ok() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn write_bytes(out: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    out.write_all(&(bytes.len() as u64).to_le_bytes())?;
    out.write_all(bytes)
}

/// Errors the worker reports when the scratch filesystem or the file-size ceiling is exhausted
/// (`ENOSPC`, `EFBIG` under `LC_ALL=C`).
fn scratch_exhausted(reply: &Value) -> bool {
    let e = &reply["error"];
    matches!(e["code"].as_str(), Some("E_IO" | "E_CC_FAILED")) && {
        let text = format!("{} {}", e["message"], e["details"]);
        text.contains("No space left on device") || text.contains("File too large")
    }
}

fn runner(out: &mut impl Write, worker: &Path, reply_limit: usize) -> Result<(), RunnerError> {
    let sandbox = |message: String| ("isolation_unavailable", "job", message, json!({}));
    let mut child = Command::new(worker).current_dir(JOB_WORK).stdin(Stdio::inherit()).stdout(Stdio::piped())
        .stderr(Stdio::inherit()).spawn().map_err(|e| sandbox(format!("cannot start the worker: {e}")))?;
    let mut reply = Vec::new();
    let read = child.stdout.take().expect("piped").take(reply_limit as u64 + 1).read_to_end(&mut reply);
    if reply.len() > reply_limit {
        let _ = child.kill();
        let _ = child.wait();
        return Err(("build_limit", "reply", "worker reply exceeds its limit".into(), json!({"bytes": reply_limit})));
    }
    let status = child.wait().map_err(|e| sandbox(format!("cannot wait for the worker: {e}")))?;
    if status.signal() == Some(libc::SIGXFSZ) {
        return Err(("build_limit", "scratch", "worker exceeded the file size limit".into(), json!({})));
    }
    if let Some(signal @ (libc::SIGABRT | libc::SIGSEGV)) = status.signal() {
        // The allocator and stack-overflow handler may terminate without a reply.
        return Err(("build_limit", "resource", "worker terminated by a signal".into(), json!({"signal": signal})));
    }
    if let Some(signal) = status.signal() {
        return Err(("isolation_unavailable", "job", "worker terminated unexpectedly".into(), json!({"signal": signal})));
    }
    read.map_err(|e| sandbox(format!("cannot read the worker reply: {e}")))?;
    let parsed: Value = serde_json::from_slice(&reply).map_err(|_| sandbox("worker reply is not JSON".into()))?;
    if parsed["ok"] == false && scratch_exhausted(&parsed) {
        return Err(("build_limit", "scratch", "build job exhausted its scratch space".into(), json!({"error": parsed["error"]})));
    }
    let code = status.code().unwrap_or(-1) as u32;
    let io = |e: io::Error| sandbox(format!("cannot write the job stream: {e}"));
    out.write_all(b"R").and_then(|_| out.write_all(&code.to_le_bytes())).and_then(|_| write_bytes(out, &reply)).map_err(io)?;
    let bundle = Path::new(JOB_WORK).join(BUNDLE);
    let bundle_io = |e: io::Error| sandbox(format!("cannot read the returned bundle: {e}"));
    let has_bundle = || match fs::symlink_metadata(&bundle) {
        Ok(meta) if meta.is_dir() => Ok(true),
        Ok(_) => Err(sandbox("returned bundle is not a directory".into())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(bundle_io(e)),
    };
    if parsed["ok"] == true && has_bundle()? {
        for (i, entry) in fs::read_dir(&bundle).map_err(bundle_io)?.enumerate() {
            let entry = entry.map_err(bundle_io)?;
            let name = entry.file_name();
            let name = name.to_str().filter(|n| valid_name(n) && i < MAX_BUNDLE_FILES)
                .ok_or_else(|| sandbox("bundle contains an unexpected entry".into()))?;
            let mut f = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(entry.path()).map_err(bundle_io)?;
            let meta = f.metadata().map_err(bundle_io)?;
            if !meta.is_file() { return Err(sandbox("bundle contains an unexpected entry".into())); }
            out.write_all(b"F").and_then(|_| write_bytes(out, name.as_bytes()))
                .and_then(|_| out.write_all(&meta.len().to_le_bytes())).map_err(io)?;
            let copied = io::copy(&mut (&mut f).take(meta.len()), out).map_err(io)?;
            if copied != meta.len() { return Err(sandbox("bundle file changed while it was returned".into())); }
        }
    }
    if parsed["ok"] == true {
        if let Ok(entries) = fs::read_dir(JOB_WORK) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let Some(hash) = name.to_str().and_then(|n| n.strip_prefix("cache-")) else { continue };
                if hash != "native" && hash.parse::<Hash>().is_err() { continue; }
                let Ok(bytes) = fs::read(entry.path()) else { continue };
                out.write_all(b"C").and_then(|_| write_bytes(out, hash.as_bytes()))
                    .and_then(|_| write_bytes(out, &bytes)).map_err(io)?;
            }
        }
    }
    out.write_all(b"E").and_then(|_| out.flush()).map_err(io)
}

// ---------------------------------------------------------------------------------------------
// Private wire 3 jobs (DESIGN.md §8.5.1, "Private wire 3").
//
// The same sandbox, profile, rlimits and descriptor hygiene as the legacy job. The runner
// (`zorn-build-job --wire3 WORKER REPLY_LIMIT`) starts the worker with the sandbox's stdin and
// stdout as its job channel, gives up its own copies, and reports only how the worker ended, in
// its exit status. The supervisor negotiates `[3]`, opens exactly one job, uploads and seals the
// inputs, finishes the job and downloads the one native binary, all under the job's wall deadline.

/// The runner could not start the worker.
const RUNNER_SPAWN_FAILED: u8 = 120;
/// The worker exceeded the file-size ceiling (`SIGXFSZ`).
const RUNNER_SCRATCH: u8 = 121;
/// The allocator or stack guard ended the worker (`SIGABRT`, `SIGSEGV`), as at the address-space limit.
const RUNNER_RESOURCE: u8 = 122;
/// Any other signal or an unrepresentable status.
const RUNNER_SIGNAL: u8 = 123;

/// Smallest worker reply budget that carries a full `get_chunk` reply of a native download.
pub const WIRE3_MIN_REPLY: usize = 128 << 10;

/// The text inputs of one wire 3 job: open private files with their validated descriptors. The
/// supervisor takes the base and grants from one authoritative host commit.
#[derive(Debug, Clone, Copy)]
pub enum JobInput<'a> {
    Seed { seed: (&'a fs::File, &'a Artifact) },
    Patch { base: (&'a fs::File, &'a Artifact), base_commit: u64, base_ir_hash: &'a Hash, patch: (&'a fs::File, &'a Artifact) },
}

/// The worker's checked facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    pub cell: String,
    pub ir_hash: Hash,
    pub state_type_hash: Hash,
    /// Sorted, disjoint from the job's grants; empty for a seed.
    pub added_caps: Vec<String>,
    /// Compiler diagnostics (warnings) of the checked program.
    pub diagnostics: Vec<Value>,
}

/// A completed wire 3 job.
#[derive(Debug)]
pub struct BuiltWire3 {
    pub checked: Checked,
    /// For a build job: the qualified native binary, validated whole (length, digest, ELF magic),
    /// in a private file created under `native_dir` and already unlinked, so the descriptor is
    /// its only reference and a failed job leaves nothing behind.
    pub native: Option<(fs::File, Artifact)>,
}

/// One disposable worker per job: negotiate `[3]`, `job_open`, upload and seal the inputs,
/// `job_finish {}`, download the native binary into `native_dir` (only when given, which also
/// makes the job build). The whole exchange runs under the profile's wall deadline; on any failure
/// the job is killed and reaped and no output is returned.
pub fn run_wire3(profile: &Profile, input: JobInput<'_>, granted: &[String], native_dir: Option<&Path>, excluded: &[&Path])
    -> Result<BuiltWire3, Rejected>
{
    run_wire3_cached(profile, input, granted, native_dir, excluded, None)
}

/// Run a wire 3 job with an optional operator-owned verified-base cache.
pub fn run_wire3_cached(profile: &Profile, input: JobInput<'_>, granted: &[String], native_dir: Option<&Path>,
    excluded: &[&Path], cache: Option<&Store>) -> Result<BuiltWire3, Rejected>
{
    profile.validate_for_wire(excluded, true)?;
    if !granted.windows(2).all(|p| p[0] < p[1]) {
        return Err(Failure::internal("managed grants are not a sorted set").into());
    }
    let build = native_dir.is_some();
    if build && profile.limits.reply < WIRE3_MIN_REPLY {
        return Err(unavailable("managed build reply budget cannot carry a native download",
            json!({"reply": profile.limits.reply, "minimum": WIRE3_MIN_REPLY})).into());
    }
    let (mut params, mut inputs) = match input {
        JobInput::Seed { seed } => (json!({"kind": "seed", "seed": seed.1, "granted": granted, "build": build}),
            vec![("seed", seed.0, seed.1)]),
        JobInput::Patch { base, base_commit, base_ir_hash, patch } => (json!({"kind": "patch", "base": base.1,
            "base_commit": base_commit, "base_ir_hash": base_ir_hash, "patch": patch.1, "granted": granted, "build": build}),
            vec![("base", base.0, base.1), ("patch", patch.0, patch.1)]),
    };
    // The staged inputs share the job's only writable filesystem with the build.
    let total = inputs.iter().try_fold(0u64, |sum, (_, _, a)| sum.checked_add(a.length));
    if total.is_none_or(|t| t > profile.limits.scratch) {
        return Err(limit("scratch", "build job inputs exceed the scratch limit", json!({"bytes": profile.limits.scratch})).into());
    }
    let deadline = Instant::now() + profile.limits.wall;
    let cache_limit = if cache.is_some() && profile.limits.reply >= WIRE3_MIN_REPLY {
        (profile.limits.scratch.saturating_sub(total.unwrap_or(0)) / 4).min(profile.limits.scratch / 8)
            .min(profile.limits.address_space / 16).min(1 << 26)
    } else { 0 };
    if cache_limit != 0 { params["cache_limit"] = json!(cache_limit); }
    let base_hash = match input { JobInput::Patch { base_ir_hash, .. } => Some(base_ir_hash), _ => None };
    let reuse = base_hash.and_then(|h| cache.and_then(|s| read_cache(profile, s, h.as_str(), cache_limit, deadline)))
        .and_then(|bytes| { let file = memory_file()?; file.write_all_at(&bytes, 0).ok()?; Some((file, Artifact::of(&bytes))) });
    if let Some((file, artifact)) = &reuse {
        params["reuse"] = json!(artifact);
        inputs.push(("reuse", file, artifact));
    }
    let native_limit = if build { cache_limit } else { 0 };
    if native_limit != 0 { params["native_limit"] = json!(native_limit); }
    let native_reuse = cache.filter(|_| native_limit != 0)
        .and_then(|s| read_cache(profile, s, "native", native_limit, deadline))
        .and_then(|bytes| { let file = memory_file()?; file.write_all_at(&bytes, 0).ok()?; Some((file, Artifact::of(&bytes))) });
    if let Some((file, artifact)) = &native_reuse {
        params["native_reuse"] = json!(artifact);
        inputs.push(("native_reuse", file, artifact));
    }
    let (job, stream) = Wire3Job::spawn(profile, deadline, native_limit)?;
    let mut client = match Client::negotiate(stream, profile.limits.reply) {
        Ok(client) => client,
        // No downgrade to the whole-text job: an incompatible worker fails the job.
        Err(e) => {
            let stderr = job.abort();
            return Err(unavailable(format!("build worker did not negotiate wire 3: {e}"), json!({"stderr": stderr})).into());
        }
    };
    let outcome = exchange(&mut client, params, &inputs, native_dir, granted, profile.limits, base_hash, cache_limit, native_limit);
    client.close();
    let wall = profile.limits.wall;
    match outcome {
        Ok((built, packs, native_pack)) => match job.reap() {
            (Some(status), _stderr) if status.success() => {
                #[cfg(feature = "bench-managed")]
                report_reuse(&_stderr);
                if let Some(cache) = cache {
                    for (hash, bytes) in packs { publish_cache(profile, cache, hash.as_str(), &bytes, cache_limit, deadline); }
                    if let Some(bytes) = native_pack { publish_cache(profile, cache, "native", &bytes, native_limit, deadline); }
                }
                Ok(built)
            }
            (status, stderr) => Err(ended(status, &stderr, wall, "abnormally after its output").into()),
        },
        Err(Abort::Refused(r)) => {
            let _ = job.abort();
            Err(r)
        }
        Err(Abort::Protocol(message)) => {
            let stderr = job.abort();
            Err(unavailable(format!("build worker broke the job protocol: {message}"), json!({"stderr": stderr})).into())
        }
        Err(Abort::Io(e)) if e.kind() == io::ErrorKind::TimedOut => {
            let _ = job.abort();
            Err(wall_limit(wall).into())
        }
        Err(Abort::Io(e)) if wire_error(&e).is_some_and(|w| matches!(w, WireError::Limit)) => {
            let _ = job.abort();
            Err(limit("reply", "worker reply exceeds its limit", json!({"bytes": profile.limits.reply})).into())
        }
        Err(Abort::Io(e)) if channel_closed(&e) => {
            // The worker went away: learn how the job ended (a budget breach or a failure).
            let (status, stderr) = job.reap();
            Err(ended(status, &stderr, wall, "before its output was collected").into())
        }
        Err(Abort::Io(e)) => {
            let stderr = job.abort();
            Err(unavailable(format!("build worker broke the job channel: {e}"), json!({"stderr": stderr})).into())
        }
    }
}

/// Startup readiness: start a worker under the profile, negotiate `[3]` and close.
pub fn probe_wire3(profile: &Profile, excluded: &[&Path]) -> Result<(), Rejected> {
    profile.validate_for_wire(excluded, true)?;
    let (job, stream) = Wire3Job::spawn(profile, Instant::now() + profile.limits.wall, 0)?;
    match Client::negotiate(stream, profile.limits.reply) {
        Ok(mut client) => {
            client.close();
            match job.reap() {
                (Some(status), _) if status.success() => Ok(()),
                (status, stderr) => Err(unavailable("startup build worker failed after negotiation",
                    json!({"status": status.and_then(|s| s.code()), "stderr": stderr})).into()),
            }
        }
        Err(e) => {
            let stderr = job.abort();
            Err(unavailable(format!("build worker does not support wire 3: {e}"), json!({"stderr": stderr})).into())
        }
    }
}

enum Abort {
    /// The worker's structured refusal, or a budget breach the supervisor detected.
    Refused(Rejected),
    /// The worker violated the job protocol.
    Protocol(String),
    /// The channel failed (including the deadline).
    Io(io::Error),
}

fn wall_limit(wall: Duration) -> Failure {
    limit("wall", "build job exceeded its wall deadline", json!({"ms": wall.as_millis() as u64}))
}

fn wire_error(e: &io::Error) -> Option<&WireError> {
    e.get_ref().and_then(|inner| inner.downcast_ref::<WireError>())
}

fn channel_closed(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe)
        || wire_error(e).is_some_and(|w| matches!(w, WireError::Incomplete))
}

/// How a job whose channel closed ended: `None` means it outlived the deadline and was killed.
fn ended(status: Option<ExitStatus>, stderr: &str, wall: Duration, when: &str) -> Failure {
    let Some(status) = status else { return wall_limit(wall) };
    match status.code() {
        Some(c) if c == i32::from(RUNNER_SCRATCH) => limit("scratch", "worker exceeded the file size limit", json!({})),
        Some(c) if c == i32::from(RUNNER_RESOURCE) => limit("resource", "worker terminated by a signal", json!({})),
        _ => unavailable(format!("build job ended {when}"),
            json!({"status": status.code(), "signal": status.signal(), "stderr": stderr})),
    }
}

/// A worker refusal of `job_finish`: compiler diagnostics move to [`Rejected::diagnostics`] as in
/// the legacy job; the exit follows the error class.
fn refusal(mut e: RpcError) -> Rejected {
    let diagnostics = match e.details.remove("diagnostics") {
        Some(Value::Array(d)) => d,
        _ => Vec::new(),
    };
    let exit = if e.code == "E_CC_FAILED" || diagnostics.iter().any(|d| d["severity"] == "error") {
        EXIT_DIAGNOSTICS
    } else if e.code == "E_IO" {
        EXIT_TARGET
    } else {
        EXIT_REFUSED
    };
    Rejected { failure: Failure::new(exit, e.code, e.message, Value::Object(e.details)), diagnostics }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NativeRef {
    transfer_id: TransferId,
    artifact: Artifact,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CacheRef {
    ir_hash: Hash,
    transfer_id: TransferId,
    artifact: Artifact,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Finished {
    cell: String,
    ir_hash: Hash,
    state_type_hash: Hash,
    added_caps: Vec<String>,
    diagnostics: Vec<Value>,
    #[serde(default)]
    native: Option<NativeRef>,
    #[serde(default)]
    caches: Vec<CacheRef>,
    #[serde(default)]
    native_cache: Option<NativeRef>,
}

fn exchange(client: &mut impl Call, params: Value, inputs: &[(&str, &fs::File, &Artifact)], native_dir: Option<&Path>,
    granted: &[String], limits: Limits, base_hash: Option<&Hash>, cache_limit: u64, native_limit: u64)
    -> Result<(BuiltWire3, Vec<(Hash, Vec<u8>)>, Option<Vec<u8>>), Abort>
{
    let protocol = |m: &str| Abort::Protocol(m.to_string());
    let opened = match client.call_value("job_open", params).map_err(Abort::Io)? {
        Ok(Value::Object(opened)) => opened,
        Ok(_) => return Err(protocol("job_open returned no upload map")),
        Err(e) => return Err(Abort::Protocol(format!("worker refused job_open: {}: {}", e.code, e.message))),
    };
    // Exactly the supplied roles, each a distinct upload of this job.
    let mut ids: Vec<TransferId> = Vec::new();
    for (role, _, _) in inputs {
        let id = opened.get(*role).and_then(|v| serde_json::from_value::<TransferId>(v.clone()).ok())
            .filter(|id| !ids.contains(id))
            .ok_or_else(|| protocol("job_open returned upload IDs that do not belong to this job"))?;
        ids.push(id);
    }
    if opened.len() != inputs.len() {
        return Err(protocol("job_open returned upload IDs that do not belong to this job"));
    }
    for ((role, file, artifact), id) in inputs.iter().zip(&ids) {
        if let Err(e) = send_file(client, id, file, artifact) {
            if matches!(*role, "reuse" | "native_reuse") && !matches!(e, MoveError::Io(_)) {
                match client.call_value("transfer_close", json!({"transfer_id": id})).map_err(Abort::Io)? {
                    Ok(_) => continue,
                    Err(e) => return Err(Abort::Protocol(format!("worker refused cache transfer close: {}: {}", e.code, e.message))),
                }
            }
            return Err(match e {
                MoveError::Io(e) => Abort::Io(e),
                MoveError::Refused(e) if e.code == "E_STORE_WRITE" => Abort::Refused(
                    limit("scratch", "build job exhausted its scratch space", json!({"error": e.message})).into()),
                MoveError::Refused(e) => Abort::Protocol(format!("worker refused an input upload: {}: {}", e.code, e.message)),
                MoveError::Invalid(e) => Abort::Protocol(e.to_string()),
            });
        }
    }
    let finished = match client.call_value("job_finish", json!({})).map_err(Abort::Io)? {
        Ok(finished) => finished,
        Err(e) => return Err(Abort::Refused(refusal(e))),
    };
    let f: Finished = serde_json::from_value(finished)
        .map_err(|e| Abort::Protocol(format!("invalid job_finish result: {e}")))?;
    let seed = base_hash.is_none();
    if f.cell.is_empty() || !f.added_caps.windows(2).all(|p| p[0] < p[1])
        || f.added_caps.iter().any(|c| granted.contains(c)) || (seed && !f.added_caps.is_empty()) {
        return Err(protocol("job_finish facts contradict the job"));
    }
    let native = match (native_dir, &f.native) {
        (None, None) => None,
        (Some(dir), Some(native)) if !ids.contains(&native.transfer_id) => Some(download(client, dir, native, limits)?),
        _ => return Err(protocol("job_finish native output contradicts the job")),
    };
    let checked = Checked { cell: f.cell, ir_hash: f.ir_hash, state_type_hash: f.state_type_hash, added_caps: f.added_caps,
        diagnostics: f.diagnostics };
    let mut packs = Vec::new();
    let mut remaining = cache_limit;
    for entry in f.caches.into_iter().take(2) {
        if cache_limit == 0 || (Some(&entry.ir_hash) != base_hash && entry.ir_hash != checked.ir_hash)
            || ids.contains(&entry.transfer_id) || entry.artifact.length > remaining { continue; }
        let Some(file) = memory_file() else { break };
        if receive_file(client, &entry.transfer_id, &entry.artifact, Kind::Binary, &file).is_err() {
            packs.clear();
            break;
        }
        let mut bytes = Vec::new();
        if (&file).read_to_end(&mut bytes).is_err() {
            packs.clear();
            break;
        }
        remaining -= entry.artifact.length;
        packs.push((entry.ir_hash, bytes));
    }
    let native_pack = f.native_cache.filter(|entry| native_limit != 0 && !ids.contains(&entry.transfer_id)
        && entry.artifact.length <= native_limit).and_then(|entry| {
            let file = memory_file()?;
            receive_file(client, &entry.transfer_id, &entry.artifact, Kind::Binary, &file).ok()?;
            let mut bytes = Vec::new();
            (&file).read_to_end(&mut bytes).ok()?;
            Some(bytes)
        });
    Ok((BuiltWire3 { checked, native }, packs, native_pack))
}

fn memory_file() -> Option<fs::File> {
    let fd = unsafe { libc::memfd_create(c"zorn-cache".as_ptr(), libc::MFD_CLOEXEC) };
    (fd >= 0).then(|| unsafe { fs::File::from_raw_fd(fd) })
}

static NATIVE: AtomicU64 = AtomicU64::new(0);

fn download(client: &mut impl Call, dir: &Path, native: &NativeRef, limits: Limits) -> Result<(fs::File, Artifact), Abort> {
    let artifact = &native.artifact;
    if artifact.length < 4 || artifact.length > limits.scratch {
        return Err(Abort::Protocol("native artifact size is outside the job budget".into()));
    }
    let path = dir.join(format!(".native-{}-{}", std::process::id(), NATIVE.fetch_add(1, Ordering::Relaxed)));
    let local = |path: &Path, action: &str, e: io::Error| Abort::Refused(Failure::io(path, action, &e).into());
    let file = fs::OpenOptions::new().read(true).write(true).create_new(true).mode(0o600)
        .custom_flags(libc::O_NOFOLLOW).open(&path).map_err(|e| local(&path, "create", e))?;
    // Unlinked at once: nothing else can name it, and an aborted download leaves nothing behind.
    fs::remove_file(&path).map_err(|e| local(&path, "unlink", e))?;
    receive_file(client, &native.transfer_id, artifact, Kind::Binary, &file).map_err(|e| match e {
        MoveError::Io(e) => Abort::Io(e),
        MoveError::Refused(e) => Abort::Protocol(format!("worker refused the native download: {}: {}", e.code, e.message)),
        MoveError::Invalid(e) => Abort::Protocol(format!("worker returned an invalid native artifact: {e}")),
    })?;
    let mut magic = [0u8; 4];
    file.read_exact_at(&mut magic, 0).map_err(|e| local(&path, "read", e))?;
    if &magic != b"\x7fELF" {
        return Err(Abort::Protocol("native artifact is not an ELF object".into()));
    }
    match client.call_value("transfer_close", json!({"transfer_id": native.transfer_id})).map_err(Abort::Io)? {
        Ok(_) => Ok((file, artifact.clone())),
        Err(e) => Err(Abort::Protocol(format!("worker refused transfer_close: {}: {}", e.code, e.message))),
    }
}

/// The job channel: the sandbox's stdin and stdout, non-blocking, every wait bounded by the job's
/// wall deadline (`TimedOut` after it).
struct JobStream {
    stdin: std::process::ChildStdin,
    stdout: std::process::ChildStdout,
    deadline: Instant,
}

fn set_nonblocking(fd: std::os::fd::RawFd) -> io::Result<()> {
    // SAFETY: plain fcntl calls on a descriptor this process owns.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn wait_ready(fd: std::os::fd::RawFd, events: libc::c_short, deadline: Instant) -> io::Result<()> {
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "build job exceeded its wall deadline"));
        }
        let ms = remaining.as_millis().clamp(1, i32::MAX as u128) as libc::c_int;
        let mut pfd = libc::pollfd { fd, events, revents: 0 };
        // SAFETY: one valid pollfd.
        match unsafe { libc::poll(&mut pfd, 1, ms) } {
            r if r > 0 => return Ok(()),
            0 => {}
            _ => {
                let e = io::Error::last_os_error();
                if e.kind() != io::ErrorKind::Interrupted { return Err(e); }
            }
        }
    }
}

impl Read for JobStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            if Instant::now() >= self.deadline { return Err(io::Error::new(io::ErrorKind::TimedOut, "build job exceeded its wall deadline")); }
            match self.stdout.read(buf) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => wait_ready(self.stdout.as_raw_fd(), libc::POLLIN, self.deadline)?,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                r => return r,
            }
        }
    }
}

impl Write for JobStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        loop {
            if Instant::now() >= self.deadline { return Err(io::Error::new(io::ErrorKind::TimedOut, "build job exceeded its wall deadline")); }
            match self.stdin.write(buf) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => wait_ready(self.stdin.as_raw_fd(), libc::POLLOUT, self.deadline)?,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                r => return r,
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}

/// The sandbox of one wire 3 job.
struct Wire3Job {
    child: Child,
    stderr: JoinHandle<io::Result<Vec<u8>>>,
    deadline: Instant,
}

impl Wire3Job {
    fn spawn(profile: &Profile, deadline: Instant, native_limit: u64) -> Result<(Wire3Job, JobStream), Rejected> {
        let limits = profile.limits;
        let mut cmd = Command::new(&profile.bwrap);
        cmd.env_clear().args(profile.bwrap_args(true, native_limit)).current_dir("/")
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        // SAFETY: only async-signal-safe calls run between fork and exec.
        unsafe { cmd.pre_exec(move || confine_child(&limits)); }
        if Instant::now() >= deadline { return Err(wall_limit(limits.wall).into()); }
        let mut child = cmd.spawn().map_err(|e| unavailable(format!("cannot start bubblewrap: {e}"), json!({"path": profile.bwrap})))?;
        let stdin = child.stdin.take().expect("piped");
        let stdout = child.stdout.take().expect("piped");
        let stderr = reader(child.stderr.take().expect("piped"), STDERR_LIMIT as u64, None);
        let job = Wire3Job { child, stderr, deadline };
        if let Err(e) = set_nonblocking(stdin.as_raw_fd()).and_then(|_| set_nonblocking(stdout.as_raw_fd())) {
            let _ = job.abort();
            return Err(unavailable(format!("cannot configure the build job channel: {e}"), json!({})).into());
        }
        Ok((job, JobStream { stdin, stdout, deadline }))
    }

    fn stderr(self) -> String {
        let bytes = self.stderr.join().ok().and_then(Result::ok).unwrap_or_default();
        String::from_utf8_lossy(&forward_phase_trace(bytes)).into_owned()
    }

    /// Kill and reap the whole job (bubblewrap's PID namespace dies with it); returns the bounded stderr.
    fn abort(mut self) -> String {
        kill(&mut self.child);
        self.stderr()
    }

    /// After the channel closed: wait for the job to end within the deadline, else kill it
    /// (`None`). Returns the exit status and the bounded stderr.
    fn reap(mut self) -> (Option<ExitStatus>, String) {
        let status = loop {
            match self.child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if Instant::now() < self.deadline => std::thread::sleep(Duration::from_millis(5)),
                _ => {
                    kill(&mut self.child);
                    break None;
                }
            }
        };
        (status, self.stderr())
    }
}

/// `zorn-build-job --wire3 WORKER REPLY_LIMIT`: run the worker on the sandbox's stdin and
/// stdout and exit with a status that says how it ended.
fn wire3_runner(args: &[std::ffi::OsString]) -> ExitCode {
    let [worker, reply] = args else {
        eprintln!("zorn-build-job: usage: --wire3 WORKER REPLY_LIMIT");
        return ExitCode::from(RUNNER_SPAWN_FAILED);
    };
    let spawned = Command::new(worker).arg("--wire3").arg(reply).current_dir(JOB_WORK)
        .stdin(Stdio::inherit()).stdout(Stdio::inherit()).stderr(Stdio::inherit()).spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(e) => {
            eprintln!("zorn-build-job: cannot start the worker: {e}");
            return ExitCode::from(RUNNER_SPAWN_FAILED);
        }
    };
    // Only the worker holds the job channel, so its exit is the supervisor's EOF.
    // SAFETY: the runner never uses its standard input or output again.
    unsafe {
        libc::close(0);
        libc::close(1);
    }
    let code = match child.wait() {
        Err(_) => RUNNER_SIGNAL,
        Ok(status) => match status.signal() {
            Some(libc::SIGXFSZ) => RUNNER_SCRATCH,
            Some(libc::SIGABRT | libc::SIGSEGV) => RUNNER_RESOURCE,
            Some(_) => RUNNER_SIGNAL,
            None => status.code().and_then(|c| u8::try_from(c).ok()).filter(|&c| c < RUNNER_SPAWN_FAILED).unwrap_or(RUNNER_SIGNAL),
        },
    };
    ExitCode::from(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::Ctx;
    use crate::pipeline::{self, Scratch};

    #[test]
    fn returned_frame_enforces_separate_reply_and_artifact_budgets() {
        let frame = |reply: &[u8], files: &[(&str, &[u8])]| {
            let mut stdout = MAGIC.to_vec();
            stdout.extend_from_slice(b"R");
            stdout.extend_from_slice(&0u32.to_le_bytes());
            write_bytes(&mut stdout, reply).unwrap();
            for &(name, bytes) in files {
                stdout.push(b'F');
                write_bytes(&mut stdout, name.as_bytes()).unwrap();
                write_bytes(&mut stdout, bytes).unwrap();
            }
            stdout.push(b'E');
            Output { stdout, stderr: vec![], status: ExitStatus::from_raw(0) }
        };
        let limits = Limits { reply: 5, scratch: 8, ..Limits::default() };
        assert!(parse_stream(&frame(b"12345", &[("one", b"12345"), ("two", b"123")]), limits).is_ok());
        for (out, which) in [
            (frame(b"123456", &[]), "reply"),
            (frame(b"12345", &[("one", b"12345"), ("two", b"1234")]), "scratch"),
        ] {
            let Err(rejected) = parse_stream(&out, limits) else { panic!("accepted oversized {which}") };
            assert_eq!(rejected.failure.code, "E_CC_FAILED");
            assert_eq!(rejected.failure.details["reason"], "build_limit");
            assert_eq!(rejected.failure.details["limit"], which);
        }
    }

    #[test]
    fn incomplete_or_mismatched_bundle_is_not_published() {
        let scratch = Scratch::new("managed-handoff").unwrap();
        let source = include_str!("../tests/fixtures/counter.zorn");
        let mut ctx = Ctx::new(true, None);
        let ast = pipeline::parse_bytes(&mut ctx, source.as_bytes(), "<seed>").unwrap();
        let ir = pipeline::check(&mut ctx, ast).unwrap();
        let report = pipeline::build(&ir, &scratch.0).unwrap();
        let job = Job::Seed { source: source.into(), granted: vec![] };
        let facts = json!({"cell": report.manifest.cell_name, "ir_hash": report.manifest.ir_hash,
            "state_type_hash": report.manifest.state_type_hash, "added_caps": []});
        let files: Vec<_> = fs::read_dir(&scratch.0).unwrap().map(|entry| {
            let entry = entry.unwrap();
            (entry.file_name().into_string().unwrap(), fs::read(entry.path()).unwrap())
        }).collect();
        let mut files: Vec<_> = files.iter().map(|(n, b)| (n.as_str(), b.as_slice())).collect();
        let dest = scratch.0.join("publish");
        let reject = |files: &[(&str, &[u8])]| {
            let r = publish_bundle(&dest, files, &facts, &job).unwrap_err();
            assert_eq!(r.failure.details["reason"], "isolation_unavailable");
            assert!(!dest.exists());
        };
        let source_index = files.iter().position(|(n, _)| *n == "source.zorn").unwrap();
        let source_file = files.swap_remove(source_index);
        reject(&files);
        files.push(source_file);
        files.iter_mut().find(|(n, _)| *n == "ir.json").unwrap().1 = b"{}";
        reject(&files);
    }
}
