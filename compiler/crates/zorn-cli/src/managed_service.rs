//! `zornd`: one supervised cell, one logical agent, one store (DESIGN.md §8.5.1).
//!
//! The daemon joins the predecessor components without reimplementing them: the agent stream it
//! inherited and the private `operator.sock` speak [`managed_wire`] v2, every verification and
//! native build is a confined [`managed_build`] job, proposals and receipts live in the
//! operator-private [`managed_ledger`], and the only writer of the cell store is the private
//! [`managed_host`] child. One mutex is the single mutation gate: it owns the host and its ledger.
//! Builds run outside it; the bases are rechecked under it immediately before dispatch.
//!
//! Added capabilities remain pending until an operator approves that exact proposal.
//! A dispatch without a proven outcome stays `dispatching` for exclusive recovery.
//!
//! A wire 3 deployment also negotiates streaming on fresh public streams (§8.5.1 A87). Its byte
//! transfers live in the supervisor's private [`TransferStore`]. A transfer moves bytes only:
//! opening, filling, sealing or reading one never creates an intent, a decision or a dispatch.

use std::fs;
use std::io::{self, BufReader, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt, FileExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::managed_build::{self, Built, BuiltWire3, Job, JobInput, Profile, Rejected};
use crate::managed_host::{recovery, ManagedHost, NativeSeed, Seed, SourceOpened};
use crate::managed_ledger::{Identity, Publication};
use crate::managed_transfer::{self as transfer, Artifact, Incoming, Kind, Negotiation, TransferError, TransferId};
use crate::managed_transfer_store::{Binding, Budgets, Reservation, Sealed, TransferStore};
use crate::managed_wire::{
    self as wire, AgentMethod, AgentMethod3, AgentResult, AgentResult3, Approval, CheckpointBriefResult,
    Endpoint, Hash, InspectResult, Method3, OperatorMethod, OperatorMethod3, OperatorResult, OperatorResult3,
    Receipt, Reply, Reply3, Request, RestartResult, ReviewOpenResult, RpcError, ServiceStatus,
    SourceOpenResult, StateParams, StateResult, SubmitParams, Success, Success3, TransferOpened, VerifyResult,
    NavigationBaseResult, NavigationRequest,
};
use crate::navigation_index::{self as navigation, NavIndex, QueryError, Refusal};
use crate::output::{EXIT_REFUSED, EXIT_TARGET, EXIT_USAGE, Failure};
use crate::reuse_store::{self, Store};

#[path = "managed_grants.rs"]
mod grants;

pub const USAGE: &str = "zornd --cell NAME --store DIR --runtime-dir DIR --agent-fd FD [--initial FILE] [--grant a,b]";
/// The operator endpoint inside the runtime directory.
pub const OPERATOR_SOCKET: &str = "operator.sock";
const BWRAP: &str = "/usr/bin/bwrap";
const HOST: &str = "zorn-host";
const RUNNER: &str = "zorn-build-job";
const WORKER: &str = "zorn-build-worker";
const BUILDS: &str = "builds";
const TRANSFERS: &str = "transfers";
const COMPILER_CACHE: &str = "compiler-cache";
/// Versions a wire 3 deployment selects from a public `negotiate` offer, in its preference order.
const PUBLIC_VERSIONS: &[u64] = &[3, 2];
const MONITOR: Duration = Duration::from_millis(20);
const STREAM_TIMEOUT: Duration = Duration::from_secs(30);
/// Verified navigation indexes kept in memory: the current program and the one before it.
const NAVIGATION_CACHE: usize = 2;
/// Concurrent operator connections; each serves one request at a time.
const OPERATOR_STREAMS: usize = 8;
/// `sun_path` holds at most 107 bytes plus NUL (`UNIX_PATH_MAX`).
const SOCKET_PATH_MAX: usize = 107;

/// Trusted launch flags. Only the operator's launcher chooses them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub cell: String,
    pub store: PathBuf,
    pub runtime: PathBuf,
    pub agent_fd: RawFd,
    pub initial: Option<PathBuf>,
    /// Sorted, distinct seed grants; `None` without `--grant`.
    pub grants: Option<Vec<String>>,
}

impl Config {
    pub fn parse(args: &[String]) -> Result<Config, Failure> {
        let usage = |message: String| Failure::usage(message, USAGE);
        let mut values: [Option<String>; 6] = Default::default();
        const NAMES: [&str; 6] = ["--cell", "--store", "--runtime-dir", "--agent-fd", "--initial", "--grant"];
        let mut it = args.iter();
        while let Some(arg) = it.next() {
            let (name, inline) = match arg.split_once('=') {
                Some((n, v)) if n.starts_with("--") => (n, Some(v.to_string())),
                _ => (arg.as_str(), None),
            };
            let slot = NAMES.iter().position(|n| *n == name)
                .ok_or_else(|| usage(format!("unknown argument {arg:?}")))?;
            let value = match inline {
                Some(v) => v,
                None => it.next().cloned().ok_or_else(|| usage(format!("{name} needs a value")))?,
            };
            if values[slot].replace(value).is_some() {
                return Err(usage(format!("{name} given more than once")));
            }
        }
        let [cell, store, runtime, fd, initial, grant] = values;
        let required = |v: Option<String>, name: &str| {
            v.filter(|v| !v.is_empty()).ok_or_else(|| usage(format!("{name} is required")))
        };
        let cell = required(cell, "--cell")?;
        if !cell.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Err(usage("--cell must be a cell identifier".into()));
        }
        let agent_fd = required(fd, "--agent-fd")?.parse::<RawFd>().ok().filter(|fd| *fd > 2)
            .ok_or_else(|| usage("--agent-fd must name an inherited descriptor above stderr".into()))?;
        let grants = match grant {
            None => None,
            Some(list) => {
                let mut grants: Vec<String> = if list.is_empty() { Vec::new() }
                    else { list.split(',').map(str::to_string).collect() };
                if grants.iter().any(|g| g.is_empty() || !g.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')) {
                    return Err(usage("--grant takes comma-separated capability names".into()));
                }
                grants.sort();
                let n = grants.len();
                grants.dedup();
                if grants.len() != n { return Err(usage("--grant names a capability twice".into())); }
                Some(grants)
            }
        };
        let initial = initial.filter(|p| !p.is_empty()).map(PathBuf::from);
        if grants.is_some() && initial.is_none() {
            return Err(usage("--grant applies only to the bootstrap seed (--initial); a reopened store keeps its recorded grants".into()));
        }
        Ok(Config {
            cell,
            store: PathBuf::from(required(store, "--store")?),
            runtime: PathBuf::from(required(runtime, "--runtime-dir")?),
            agent_fd,
            initial,
            grants,
        })
    }
}

/// The executables the supervisor selects: never chosen by a client.
pub struct Tools {
    pub host: PathBuf,
    pub profile: Profile,
}

impl Tools {
    /// `$ZORN_HOST` (operator environment), else `zorn-host` next to this executable,
    /// else `runtime/build/` of the source checkout containing it. The build runner and worker
    /// must be installed next to this executable; bubblewrap is the system one.
    pub fn locate() -> Result<Tools, Failure> {
        let exe = std::env::current_exe().map_err(|e| Failure::io("zornd", "locate", &e))?;
        let dir = exe.parent().unwrap_or(Path::new("/"));
        let not_found = |what: &str, tried: Vec<PathBuf>| Failure::new(EXIT_TARGET, "E_HOST_NOT_FOUND",
            format!("cannot find {what}"), json!({"tried": tried}));
        let host = match std::env::var_os("ZORN_HOST").filter(|p| !p.is_empty()) {
            Some(path) => {
                let path = PathBuf::from(path);
                if !path.is_file() { return Err(not_found(HOST, vec![path])); }
                path
            }
            None => {
                let mut tried = vec![dir.join(HOST)];
                tried.extend(exe.ancestors().skip(1).map(|r| r.join("runtime").join("build").join(HOST)));
                tried.into_iter().find(|p| p.is_file())
                    .ok_or_else(|| not_found(HOST, vec![dir.join(HOST)]))?
            }
        };
        let host = fs::canonicalize(&host).map_err(|e| Failure::io(&host, "resolve", &e))?;
        Ok(Tools { host, profile: Profile::system(BWRAP, dir.join(RUNNER), dir.join(WORKER)) })
    }
}

fn private_dir(path: &Path) -> io::Result<()> {
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
        _ => (),
    }
    let m = fs::symlink_metadata(path)?;
    if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o7777 != 0o700 {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "expected an operator-private 0700 directory"));
    }
    Ok(())
}

fn compiler_cache(runtime: &Path, store: &Path, runtime_handle: &fs::File) -> Option<Store> {
    let root = runtime.join(COMPILER_CACHE);
    if !reuse_store::enabled() || root.starts_with(store) || store.starts_with(&root) { return None; }
    Store::at(&PathBuf::from(format!("/proc/self/fd/{}/{}", runtime_handle.as_raw_fd(), COMPILER_CACHE)))
}

/// Takes ownership of the inherited agent stream after checking that it is a connected
/// `AF_UNIX` stream socket. It never reaches a child: it is marked close-on-exec at once.
fn agent_stream(fd: RawFd) -> Result<UnixStream, Failure> {
    let refuse = |why: String| Failure::new(EXIT_USAGE, "E_USAGE", format!("--agent-fd {fd}: {why}"), json!({"fd": fd}));
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
        return Err(refuse(io::Error::last_os_error().to_string()));
    }
    let mut kind: libc::c_int = 0;
    let mut size = size_of::<libc::c_int>() as libc::socklen_t;
    if unsafe { libc::getsockopt(fd, libc::SOL_SOCKET, libc::SO_TYPE, (&raw mut kind).cast(), &mut size) } < 0 {
        return Err(refuse(io::Error::last_os_error().to_string()));
    }
    if kind != libc::SOCK_STREAM { return Err(refuse("not a stream socket".into())); }
    if unsafe { libc::getsockopt(fd, libc::SOL_SOCKET, libc::SO_DOMAIN, (&raw mut kind).cast(), &mut size) } < 0 {
        return Err(refuse(io::Error::last_os_error().to_string()));
    }
    if kind != libc::AF_UNIX { return Err(refuse("not a Unix stream".into())); }
    let stream = unsafe { UnixStream::from_raw_fd(fd) };
    stream.peer_addr().map_err(|e| refuse(format!("not a connected Unix stream ({e})")))?;
    stream.set_nonblocking(false).map_err(|e| refuse(e.to_string()))?;
    Ok(stream)
}

fn store_failure(e: io::Error, action: &str) -> Failure {
    let code = match e.kind() {
        io::ErrorKind::WouldBlock => "E_STORE_LOCKED",
        io::ErrorKind::NotFound => "E_NO_STORE",
        io::ErrorKind::InvalidData => "E_STORE_CORRUPT",
        io::ErrorKind::InvalidInput | io::ErrorKind::PermissionDenied => "E_STORE_MISMATCH",
        _ => "E_STORE_WRITE",
    };
    Failure::new(EXIT_REFUSED, code, format!("cannot {action} the managed store: {e}"), json!({}))
}

fn rpc(code: &str, message: impl Into<String>, details: Map<String, Value>) -> RpcError {
    RpcError { code: code.into(), message: message.into(), details }
}

fn details(value: Value) -> Map<String, Value> {
    match value { Value::Object(map) => map, _ => Map::new() }
}

fn busy(status: ServiceStatus, reason: &str) -> RpcError {
    rpc("E_CELL_BUSY", "the managed cell is not ready; no request was dispatched",
        details(json!({"status": status, "reason": reason})))
}

fn degraded(status: ServiceStatus) -> ServiceStatus {
    if status == ServiceStatus::Ready { ServiceStatus::Recovering } else { status }
}

/// A method outside the endpoint's negotiated table.
fn unavailable() -> RpcError {
    RpcError::with_reason("E_UNKNOWN_METHOD", "method is not available on this endpoint", "unknown_method")
}

fn protocol_version(supported: &[u64]) -> RpcError {
    rpc("E_PROTOCOL_VERSION", "unsupported or out-of-phase managed protocol version",
        details(json!({"supported": supported})))
}

fn transfer_error(e: TransferError) -> RpcError {
    e.into()
}

/// The `v` and `method` of a request line, for routing before its full decode.
fn head(line: &[u8]) -> Option<(u64, String)> {
    #[derive(Deserialize)]
    struct Head { v: u64, method: String }
    serde_json::from_slice::<Head>(line).ok().map(|h| (h.v, h.method))
}

fn internal(message: &str) -> RpcError {
    rpc("E_INTERNAL", message, Map::new())
}

fn query_error(e: QueryError) -> RpcError {
    match e {
        QueryError::Refused(Refusal { code, details: d }) => {
            let message = match code {
                "E_NAVIGATION_STALE_BASE" => "the request's base is not the published program; observe the base again",
                "E_BAD_REQUEST" => "not a valid navigation request for this program",
                _ => "navigation request refused",
            };
            rpc(code, message, details(d))
        }
        QueryError::NotStatic => rpc("E_NAVIGATION_DENIED", "no window is authorized on a delegated managed stream",
            details(json!({"reason": "no_authorized_window"}))),
        QueryError::WrongIndex => internal("navigation index of another program"),
    }
}

fn unknown_proposal() -> RpcError {
    RpcError::with_reason("E_BAD_REQUEST", "no proposal with this ID", "unknown_proposal")
}

fn ledger_error(e: io::Error) -> RpcError {
    match e.kind() {
        io::ErrorKind::NotFound => unknown_proposal(),
        io::ErrorKind::WouldBlock => busy(ServiceStatus::Ready, "dispatch_unresolved"),
        io::ErrorKind::InvalidData => RpcError::with_reason(
            "E_STORE_CORRUPT", "the managed control ledger references an invalid source object", "control_ledger"),
        _ => busy(ServiceStatus::Recovering, "control_ledger"),
    }
}

fn rejected(r: Rejected) -> RpcError {
    let mut map = details(r.failure.details);
    if !r.diagnostics.is_empty() { map.insert("diagnostics".into(), Value::Array(r.diagnostics)); }
    rpc(&r.failure.code, r.failure.message, map)
}

/// A published bundle under `RUNTIME/builds`, removed when the request is finished.
struct Bundle(PathBuf);

impl Drop for Bundle {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

/// One base sample of the live cell, taken under the mutation gate.
struct Base {
    commit_id: u64,
    ir_hash: Hash,
    grants: Vec<String>,
}

pub struct Daemon {
    cell: String,
    gate: Mutex<Option<ManagedHost>>,
    profile: Profile,
    /// Trees no build job may bind: store, runtime directory, the operator's home.
    excluded: Vec<PathBuf>,
    builds: PathBuf,
    cache: Option<Store>,
    /// Canonical private paths, never shown to a client.
    private: Vec<String>,
    serial: AtomicU64,
    operators: AtomicUsize,
    restarts: Mutex<Restarts>,
    restarted: Condvar,
    wire3_backend: bool,
    worker_negotiated: bool,
    /// Sticky after both private peers and the durable store have qualified.
    public_wire3: AtomicBool,
    transfers: TransferStore,
    /// Navigation indexes by `ir_hash`, most recently used first (§8.8.3). Facts depend only on
    /// the IR, so an entry never needs invalidation; the base is compared under the gate.
    navigation: Mutex<Vec<Arc<NavIndex>>>,
}

struct Restarts {
    requested: u64,
    completed: u64,
    status: ServiceStatus,
}

static SHUTDOWN: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) { SHUTDOWN.store(true, Ordering::SeqCst); }

impl Daemon {
    fn new(cell: String, profile: Profile, excluded: Vec<PathBuf>, builds: PathBuf, cache: Option<Store>,
        private: Vec<String>, transfers: TransferStore) -> Daemon
    {
        Daemon {
            cell, gate: Mutex::new(None), profile, excluded, builds, cache, private, serial: AtomicU64::new(1),
            operators: AtomicUsize::new(0),
            restarts: Mutex::new(Restarts { requested: 0, completed: 0, status: ServiceStatus::Starting }),
            restarted: Condvar::new(), wire3_backend: false, worker_negotiated: false,
            public_wire3: AtomicBool::new(false), transfers, navigation: Mutex::new(Vec::new()),
        }
    }

    /// Install the opened host. Public wire 3 is offered only if the host negotiated private wire 3
    /// over a durable transfer contract and a startup build worker negotiated it too.
    fn install(&mut self, host: ManagedHost, worker_negotiated: bool) {
        self.wire3_backend = host.uses_wire3();
        self.worker_negotiated = worker_negotiated;
        self.public_wire3.store(host.wire3_ready(worker_negotiated), Ordering::Release);
        *self.gate.get_mut().unwrap_or_else(|p| p.into_inner()) = Some(host);
    }

    /// A supervisor in this process around an already opened host, with its private scratch under
    /// `runtime`. Serve streams with [`Daemon::serve`]; the caller owns host supervision.
    pub fn in_process(cell: &str, host: ManagedHost, runtime: &Path, profile: Profile, budgets: Budgets,
        worker_negotiated: bool) -> io::Result<Arc<Daemon>>
    {
        let runtime = fs::canonicalize(runtime)?;
        let runtime_handle = fs::File::open(&runtime)?;
        let builds = runtime.join(BUILDS);
        private_dir(&builds)?;
        let transfers = TransferStore::open(&runtime.join(TRANSFERS), budgets)?;
        let store = host.store_root().to_owned();
        let cache = compiler_cache(&runtime, &store, &runtime_handle);
        let mut daemon = Daemon::new(cell.into(), profile, vec![runtime.clone(), store.clone()], builds, cache,
            vec![runtime.display().to_string(), store.display().to_string()], transfers);
        daemon.install(host, worker_negotiated);
        Ok(Arc::new(daemon))
    }

    /// Whether fresh public streams can negotiate wire 3.
    pub fn wire3(&self) -> bool {
        self.public_wire3.load(Ordering::Acquire)
    }

    pub fn transfers(&self) -> &TransferStore {
        &self.transfers
    }

    /// Run `f` under the mutation gate (`None` while shutting down).
    pub fn with_host<R>(&self, f: impl FnOnce(&mut ManagedHost) -> R) -> Option<R> {
        self.lock().as_mut().map(f)
    }

    fn lock(&self) -> MutexGuard<'_, Option<ManagedHost>> {
        self.gate.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn scrub_text(&self, text: &mut String) {
        for p in &self.private {
            if text.contains(p.as_str()) { *text = text.replace(p.as_str(), "<private>"); }
        }
    }

    fn scrub_value(&self, value: &mut Value) {
        match value {
            Value::String(s) => self.scrub_text(s),
            Value::Array(items) => items.iter_mut().for_each(|v| self.scrub_value(v)),
            Value::Object(map) => map.values_mut().for_each(|v| self.scrub_value(v)),
            _ => (),
        }
    }

    fn scrub(&self, mut e: RpcError) -> RpcError {
        self.scrub_text(&mut e.message);
        e.details.values_mut().for_each(|v| self.scrub_value(v));
        e
    }

    fn build(&self, job: &Job, publish: Option<&Path>) -> Result<Built, (u8, RpcError)> {
        let excluded: Vec<&Path> = self.excluded.iter().map(PathBuf::as_path).collect();
        #[cfg(feature = "bench-managed")]
        let start = Instant::now();
        let result = managed_build::run_cached(&self.profile, job, publish, &excluded, self.cache.as_ref());
        #[cfg(feature = "bench-managed")]
        eprintln!("bench build_ns {}", start.elapsed().as_nanos());
        result.map_err(|r| (r.failure.exit, self.scrub(rejected(r))))
    }

    fn build3(&self, input: JobInput<'_>, grants: &[String], native_dir: Option<&Path>) -> Result<BuiltWire3, (u8, RpcError)> {
        let excluded: Vec<&Path> = self.excluded.iter().map(PathBuf::as_path).collect();
        #[cfg(feature = "bench-managed")]
        let start = Instant::now();
        let result = managed_build::run_wire3_cached(&self.profile, input, grants, native_dir, &excluded, self.cache.as_ref());
        #[cfg(feature = "bench-managed")]
        eprintln!("bench build_ns {}", start.elapsed().as_nanos());
        result.map_err(|r| (r.failure.exit, self.scrub(rejected(r))))
    }

    fn inline_file(&self, source: &str) -> Result<(Reservation, fs::File, Artifact), RpcError> {
        let artifact = Artifact::of(source.as_bytes());
        let reservation = self.transfers.admit(artifact.length).map_err(transfer_error)?;
        let file = self.transfers.pin_file(artifact.length)
            .and_then(|file| file.write_all_at(source.as_bytes(), 0).map(|()| file))
            .map_err(|e| transfer_error(TransferError::store(&e)))?;
        Ok((reservation, file, artifact))
    }

    fn bundle_path(&self) -> PathBuf {
        self.builds.join(format!("{}.zornbundle", self.serial.fetch_add(1, Ordering::Relaxed)))
    }

    /// A host-dependent operation failed: report the service as recovering, never as ready.
    /// Never poll or launch here: `PR_SET_PDEATHSIG` binds the host to the thread that spawned
    /// it, so only the daemon's main thread starts one. Its monitor notices the lost stream.
    fn host_unavailable(host: &mut ManagedHost, e: &io::Error) -> RpcError {
        if e.kind() != io::ErrorKind::WouldBlock { eprintln!("zornd: private host unavailable: {e}"); }
        busy(degraded(host.status()), "host_unavailable")
    }

    fn operator_mutation<T>(&self, host: &mut ManagedHost, method: &str,
        call: impl FnOnce(&mut ManagedHost) -> io::Result<Result<T, RpcError>>) -> Result<T, RpcError> {
        if host.status() != ServiceStatus::Ready { return Err(busy(host.status(), "host_unavailable")); }
        let unresolved = match call(host) {
            Ok(Ok(value)) => return Ok(value),
            Ok(Err(e)) if e.details.get("indeterminate") != Some(&Value::Bool(true)) => return Err(self.scrub(e)),
            Ok(Err(e)) => e.message,
            Err(e) => e.to_string(),
        };
        eprintln!("zornd: {method} needs exclusive recovery: {unresolved}");
        host.interrupt_dispatch();
        Err(rpc("E_TRANSPORT", format!("{method} outcome is not confirmed"),
            details(json!({"status": host.status(), "reason": "host_mutation_unresolved"}))))
    }

    fn base(host: &mut ManagedHost) -> Result<Base, RpcError> {
        if host.status() != ServiceStatus::Ready { return Err(busy(host.status(), "host_unavailable")); }
        let info = host.inspect().map_err(|e| Self::host_unavailable(host, &e))?;
        match (info.status, info.commit_id, info.ir_hash, info.granted) {
            (ServiceStatus::Ready, Some(commit_id), Some(ir_hash), Some(grants)) => Ok(Base { commit_id, ir_hash, grants }),
            _ => Err(busy(host.status(), "host_unavailable")),
        }
    }

    fn stale(base: &Base, commit: u64, ir_hash: &Hash) -> Result<(), RpcError> {
        if base.commit_id == commit && base.ir_hash == *ir_hash { return Ok(()); }
        Err(rpc("E_PATCH_STALE_BASE", "the proposal's base is not the current durable commit",
            details(json!({"base_commit": commit, "base_ir_hash": ir_hash,
                "commit_id": base.commit_id, "ir_hash": base.ir_hash}))))
    }

    /// Base source, its commit and grants as one sample, checked against the request.
    fn patch_job(&self, base_commit: u64, base_ir_hash: &Hash, source: impl Into<String>) -> Result<(Base, Job), RpcError> {
        let mut guard = self.lock();
        let host = guard.as_mut().ok_or_else(|| busy(ServiceStatus::Recovering, "shutting_down"))?;
        let base = Self::base(host)?;
        Self::stale(&base, base_commit, base_ir_hash)?;
        let text = host.source().map_err(|e| Self::host_unavailable(host, &e))?;
        // `source` samples the same durable head; only this gate could have moved it.
        Self::stale(&base, text.commit_id, &text.ir_hash)?;
        let job = Job::Patch { base_source: text.text, base_ir_hash: base.ir_hash.clone(),
            granted: base.grants.clone(), source: source.into() };
        Ok((base, job))
    }

    pub fn agent(&self, method: AgentMethod) -> Reply {
        let result = match method {
            AgentMethod::Inspect(_) => AgentResult::Inspect(self.inspect()),
            AgentMethod::Source(_) => {
                let mut guard = self.lock();
                let host = guard.as_mut().ok_or_else(|| busy(ServiceStatus::Recovering, "shutting_down"))?;
                AgentResult::Source(host.source().map_err(|e| {
                    // A wire 3 backend refuses to inline more than the wire 2 bound (§8.5.1).
                    if self.wire3_backend && e.kind() == io::ErrorKind::FileTooLarge { return protocol_version(&[3]); }
                    Self::host_unavailable(host, &e)
                })?)
            }
            AgentMethod::State(params) => AgentResult::State(self.state(&params)?),
            AgentMethod::Verify(p) if self.wire3_backend => {
                let (_reservation, file, artifact) = self.inline_file(&p.source)?;
                AgentResult::Verify(self.verify3(p.base_commit, &p.base_ir_hash, (&file, &artifact))?)
            }
            AgentMethod::Verify(p) => {
                let (_, job) = self.patch_job(p.base_commit, &p.base_ir_hash, p.source)?;
                AgentResult::Verify(facts(&self.build(&job, None).map_err(|(_, e)| e)?)?)
            }
            AgentMethod::Submit(p) if self.wire3_backend => {
                let (_reservation, file, artifact) = self.inline_file(&p.source)?;
                AgentResult::Submit(self.submit3(p.base_commit, &p.base_ir_hash, &p.nonce, (&file, &artifact))?)
            }
            AgentMethod::Submit(p) => AgentResult::Submit(self.submit(&p)?),
            AgentMethod::Proposal(p) => AgentResult::Proposal(self.proposal(&p.proposal_id)?),
            AgentMethod::NavigationBase(_) => AgentResult::NavigationBase(self.navigation_base()?),
            AgentMethod::Navigate(request) => AgentResult::Navigate(self.navigate(&request)?),
        };
        Ok(Success::Agent(result))
    }

    fn state(&self, params: &StateParams) -> Result<StateResult, RpcError> {
        let mut guard = self.lock();
        let host = guard.as_mut().ok_or_else(|| busy(ServiceStatus::Recovering, "shutting_down"))?;
        let state = host.state(params).map_err(|e| Self::host_unavailable(host, &e))?;
        state.map_err(|e| self.scrub(e))
    }

    fn proposal(&self, id: &Hash) -> Result<Receipt, RpcError> {
        let mut guard = self.lock();
        let host = guard.as_mut().ok_or_else(|| busy(ServiceStatus::Recovering, "shutting_down"))?;
        Ok(host.ledger().proposal(id).map_err(ledger_error)?.clone())
    }

    /// The published base under the gate.
    fn published(host: &mut ManagedHost) -> Result<navigation::Base, RpcError> {
        if host.status() != ServiceStatus::Ready { return Err(busy(host.status(), "host_unavailable")); }
        host.navigation_base().map_err(|e| Self::host_unavailable(host, &e))
    }

    /// Agent `navigation_base {}` (§8.8.3).
    fn navigation_base(&self) -> Result<NavigationBaseResult, RpcError> {
        let mut guard = self.lock();
        let host = guard.as_mut().ok_or_else(|| busy(ServiceStatus::Recovering, "shutting_down"))?;
        Ok(NavigationBaseResult { base: Self::published(host)? })
    }

    /// Agent `navigate` (§8.8.3): one static §8.8 query against the published program of this
    /// cell. Authorization precedes any host access; the whole base is compared with one
    /// verified sample under the mutation gate; the answer depends only on that `ir_hash`.
    /// Nothing is journaled, built, proposed or dispatched.
    fn navigate(&self, request: &NavigationRequest) -> Result<Value, RpcError> {
        let bytes = request.as_str().as_bytes();
        let shape = navigation::Base { target: "-".into(), generation: 0, ir_hash: "0".repeat(64), commit_id: None };
        if let Err(QueryError::NotStatic) = navigation::precheck(bytes, &shape) {
            return Err(query_error(QueryError::NotStatic));
        }
        let mut guard = self.lock();
        let host = guard.as_mut().ok_or_else(|| busy(ServiceStatus::Recovering, "shutting_down"))?;
        let current = Self::published(host)?;
        navigation::precheck(bytes, &current).map_err(query_error)?;
        let index = match self.cached_index(&current.ir_hash) {
            Some(index) => index,
            None => {
                // Read under the gate that took the sample, so these are that generation's bytes.
                let hash: Hash = current.ir_hash.parse().map_err(|_| internal("published ir_hash"))?;
                let (ir, reservation) = if host.uses_wire3() {
                    let opened = host.source_open_ir(current.commit_id.expect("managed base has a commit"), &hash)
                        .map_err(|e| Self::host_unavailable(host, &e))?.map_err(|e| self.scrub(e))?;
                    let (reservation, file) = self.copy_source(host, &opened, true)?;
                    drop(guard);
                    let length = usize::try_from(opened.artifact.length)
                        .map_err(|_| transfer_error(TransferError::limit("memory", opened.artifact.length)))?;
                    let mut ir = Vec::new();
                    ir.try_reserve_exact(length)
                        .map_err(|_| transfer_error(TransferError::limit("memory", opened.artifact.length)))?;
                    (&file).read_to_end(&mut ir)
                        .map_err(|e| transfer_error(TransferError::store(&e)))?;
                    (ir, Some(reservation))
                } else {
                    let ir = host.source_ir(&hash).map_err(|e| Self::host_unavailable(host, &e))?;
                    drop(guard);
                    (ir, None)
                };
                let built = navigation::build_index(&ir)
                    .map_err(|e| internal(&format!("cannot index the published IR: {e}")))?;
                if built.ir_hash() != current.ir_hash { return Err(internal("navigation index of another program")); }
                drop(reservation);
                self.remember_index(Arc::new(built))
            }
        };
        index.query(bytes, &current).map_err(query_error)
    }

    fn cached_index(&self, ir_hash: &str) -> Option<Arc<NavIndex>> {
        let mut cache = self.navigation.lock().unwrap_or_else(|p| p.into_inner());
        let at = cache.iter().position(|index| index.ir_hash() == ir_hash)?;
        let index = cache.remove(at);
        cache.insert(0, Arc::clone(&index));
        Some(index)
    }

    fn remember_index(&self, index: Arc<NavIndex>) -> Arc<NavIndex> {
        let mut cache = self.navigation.lock().unwrap_or_else(|p| p.into_inner());
        cache.retain(|old| old.ir_hash() != index.ir_hash());
        cache.insert(0, Arc::clone(&index));
        cache.truncate(NAVIGATION_CACHE);
        index
    }

    fn open_source(&self, host: &mut ManagedHost) -> Result<SourceOpened, RpcError> {
        if host.status() != ServiceStatus::Ready { return Err(busy(host.status(), "host_unavailable")); }
        host.source_open().map_err(|e| Self::host_unavailable(host, &e))?.map_err(|e| self.scrub(e))
    }

    /// Copy the pinned source under the mutation gate and release the host's reference.
    fn copy_source(&self, host: &mut ManagedHost, opened: &SourceOpened, ir: bool) -> Result<(Reservation, fs::File), RpcError> {
        let copied = (|| {
            let reservation = self.transfers.admit(opened.artifact.length).map_err(transfer_error)?;
            let file = self.transfers.pin_file(opened.artifact.length)
                .map_err(|e| transfer_error(TransferError::store(&e)))?;
            let received = if ir {
                host.receive_ir(&opened.transfer_id, &opened.artifact, &file)
            } else {
                host.receive(&opened.transfer_id, &opened.artifact, Kind::Text, &file)
            };
            received.map_err(|e| Self::host_unavailable(host, &e))?.map_err(|e| self.scrub(e))?;
            Ok((reservation, file))
        })();
        if let Err(e) = host.transfer_close(&opened.transfer_id) {
            let unavailable = Self::host_unavailable(host, &e);
            if copied.is_ok() { return Err(unavailable); }
        }
        copied
    }

    fn source_open(&self) -> Result<SourceOpenResult, RpcError> {
        let mut guard = self.lock();
        let host = guard.as_mut().ok_or_else(|| busy(ServiceStatus::Recovering, "shutting_down"))?;
        let opened = self.open_source(host)?;
        let (reservation, file) = self.copy_source(host, &opened, false)?;
        drop(guard);
        let binding = Binding::Source { commit_id: opened.commit_id, ir_hash: opened.ir_hash.clone() };
        let transfer_id = self.transfers.open_download(Endpoint::Agent, binding, reservation, file, opened.artifact.clone())
            .map_err(transfer_error)?;
        Ok(SourceOpenResult { transfer_id, artifact: opened.artifact, commit_id: opened.commit_id, ir_hash: opened.ir_hash })
    }

    fn patch_base3(&self, commit: u64, hash: &Hash) -> Result<(Base, Reservation, fs::File, Artifact), RpcError> {
        let mut guard = self.lock();
        let host = guard.as_mut().ok_or_else(|| busy(ServiceStatus::Recovering, "shutting_down"))?;
        let opened = self.open_source(host)?;
        let base = Base { commit_id: opened.commit_id, ir_hash: opened.ir_hash.clone(), grants: opened.granted.clone() };
        if let Err(stale) = Self::stale(&base, commit, hash) {
            let _ = host.transfer_close(&opened.transfer_id);
            return Err(stale);
        }
        let (reservation, file) = self.copy_source(host, &opened, false)?;
        Ok((base, reservation, file, opened.artifact))
    }

    fn sealed_patch(&self, id: &TransferId) -> Result<(u64, Hash, Sealed), RpcError> {
        let sealed = self.transfers.sealed(Endpoint::Agent, id).map_err(transfer_error)?;
        let Binding::Patch { base_commit, base_ir_hash } = sealed.binding() else {
            return Err(transfer_error(TransferError::state("wrong_direction", None)));
        };
        Ok((*base_commit, base_ir_hash.clone(), sealed))
    }

    /// Pin the immutable ledger object together with its checked metadata and current receipt.
    fn review_open(&self, id: &Hash) -> Result<ReviewOpenResult, RpcError> {
        let (file, approval, decision, receipt) = {
            let mut guard = self.lock();
            let host = guard.as_mut().ok_or_else(|| busy(ServiceStatus::Recovering, "shutting_down"))?;
            let ledger = host.ledger();
            let (file, approval, decision) = ledger.review_file(id).map_err(ledger_error)?;
            (file, approval, decision, ledger.proposal(id).map_err(ledger_error)?.clone())
        };
        let reservation = self.transfers.admit(approval.patch.length).map_err(transfer_error)?;
        let binding = Binding::Review { proposal_id: id.clone() };
        let transfer_id = self.transfers.open_download(Endpoint::Operator, binding, reservation, file, approval.patch.clone())
            .map_err(transfer_error)?;
        Ok(ReviewOpenResult { transfer_id, cell: self.cell.clone(), approval, decision, receipt })
    }

    /// One negotiated wire 3 call. Transfer verbs touch only this supervisor's store.
    pub fn dispatch3(&self, endpoint: Endpoint, method: Method3) -> Reply3 {
        let role = endpoint;
        let t = &self.transfers;
        let result = match method {
            Method3::Agent(m) if endpoint == Endpoint::Agent => Success3::Agent(match m {
                AgentMethod3::Inspect(_) => AgentResult3::Inspect(self.inspect()),
                AgentMethod3::State(p) => AgentResult3::State(self.state(&p)?),
                AgentMethod3::Proposal(p) => AgentResult3::Proposal(self.proposal(&p.proposal_id)?),
                AgentMethod3::SourceOpen(_) => AgentResult3::SourceOpen(self.source_open()?),
                AgentMethod3::PatchOpen(p) => {
                    // The base is bound, not checked: an old proposal can still be uploaded to
                    // recover its receipt.
                    let binding = Binding::Patch { base_commit: p.base_commit, base_ir_hash: p.base_ir_hash };
                    let transfer_id = t.open_upload(role, binding, p.patch, Kind::Text).map_err(transfer_error)?;
                    AgentResult3::PatchOpen(TransferOpened { transfer_id })
                }
                AgentMethod3::Verify(p) => {
                    let (commit, hash, sealed) = self.sealed_patch(&p.transfer_id)?;
                    AgentResult3::Verify(self.verify3(commit, &hash, (sealed.file(), sealed.artifact()))?)
                }
                AgentMethod3::Submit(p) => {
                    let (commit, hash, sealed) = self.sealed_patch(&p.transfer_id)?;
                    AgentResult3::Submit(self.submit3(commit, &hash, &p.nonce, (sealed.file(), sealed.artifact()))?)
                }
                AgentMethod3::GetChunk(p) => AgentResult3::GetChunk(t.get_chunk(role, &p).map_err(transfer_error)?),
                AgentMethod3::PutChunk(p) => AgentResult3::PutChunk(transfer::NextOffset {
                    next_offset: t.put_chunk(role, &p).map_err(transfer_error)? }),
                AgentMethod3::PutStatus(p) => {
                    let (next_offset, sealed) = t.put_status(role, &p.transfer_id).map_err(transfer_error)?;
                    AgentResult3::PutStatus(transfer::PutStatus { next_offset, sealed })
                }
                AgentMethod3::PutSeal(p) => AgentResult3::PutSeal(transfer::Sealed {
                    artifact: t.put_seal(role, &p.transfer_id).map_err(transfer_error)? }),
                AgentMethod3::TransferClose(p) => {
                    t.close(role, &p.transfer_id);
                    AgentResult3::TransferClose(transfer::Empty {})
                }
                AgentMethod3::NavigationBase(_) => AgentResult3::NavigationBase(self.navigation_base()?),
                AgentMethod3::Navigate(request) => AgentResult3::Navigate(self.navigate(&request)?),
            }),
            Method3::Operator(m) if endpoint == Endpoint::Operator => Success3::Operator(match m {
                OperatorMethod3::ReviewOpen(p) => OperatorResult3::ReviewOpen(self.review_open(&p.proposal_id)?),
                OperatorMethod3::Approve(p) =>
                    OperatorResult3::Approve(self.approve3(&p.approval.proposal_id, Some(&p.approval))?),
                OperatorMethod3::Deny(p) => match self.operator(OperatorMethod::Deny(p))? {
                    Success::Operator(OperatorResult::Deny(r)) => OperatorResult3::Deny(r),
                    _ => unreachable!("deny returns its receipt"),
                },
                OperatorMethod3::Resume(p) => match self.operator(OperatorMethod::Resume(p))? {
                    Success::Operator(OperatorResult::Resume(r)) => OperatorResult3::Resume(r),
                    _ => unreachable!("resume returns its status"),
                },
                OperatorMethod3::Restart(p) => match self.operator(OperatorMethod::Restart(p))? {
                    Success::Operator(OperatorResult::Restart(r)) => OperatorResult3::Restart(r),
                    _ => unreachable!("restart returns its status"),
                },
                OperatorMethod3::Checkpoint(_) => {
                    let mut guard = self.lock();
                    let host = guard.as_mut().ok_or_else(|| busy(ServiceStatus::Recovering, "shutting_down"))?;
                    let c = self.operator_mutation(host, "checkpoint", ManagedHost::checkpoint_brief)?;
                    OperatorResult3::Checkpoint(CheckpointBriefResult { bytes: c.bytes, tick: c.tick })
                }
                OperatorMethod3::GetChunk(p) => OperatorResult3::GetChunk(t.get_chunk(role, &p).map_err(transfer_error)?),
                OperatorMethod3::PutChunk(p) => OperatorResult3::PutChunk(transfer::NextOffset {
                    next_offset: t.put_chunk(role, &p).map_err(transfer_error)? }),
                OperatorMethod3::PutStatus(p) => {
                    let (next_offset, sealed) = t.put_status(role, &p.transfer_id).map_err(transfer_error)?;
                    OperatorResult3::PutStatus(transfer::PutStatus { next_offset, sealed })
                }
                OperatorMethod3::PutSeal(p) => OperatorResult3::PutSeal(transfer::Sealed {
                    artifact: t.put_seal(role, &p.transfer_id).map_err(transfer_error)? }),
                OperatorMethod3::TransferClose(p) => {
                    t.close(role, &p.transfer_id);
                    OperatorResult3::TransferClose(transfer::Empty {})
                }
            }),
            // The endpoint selected the table; a mismatch cannot be decoded from the wire.
            _ => return Err(unavailable()),
        };
        Ok(result)
    }

    fn inspect(&self) -> InspectResult {
        let mut guard = self.lock();
        let fallback = |status| InspectResult { cell: self.cell.clone(), status, host_status: None, last_fault: None,
            restored_tick: None, skipped_exec: None, commit_id: None, ir_hash: None, state_type_hash: None, granted: None };
        let Some(host) = guard.as_mut() else { return fallback(ServiceStatus::Recovering) };
        match host.inspect() {
            Ok(result) => result,
            Err(e) => {
                let _ = Self::host_unavailable(host, &e);
                fallback(degraded(host.status()))
            }
        }
    }

    fn existing(host: &mut ManagedHost, id: &Hash) -> Result<Option<Receipt>, RpcError> {
        match host.ledger().proposal(id) {
            Ok(receipt) => Ok(Some(receipt.clone())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(ledger_error(e)),
        }
    }

    /// Only a newly synced `dispatching` transition authorizes this call, under the same gate.
    fn dispatch(&self, host: &mut ManagedHost, id: &Hash, base: Base, checked: VerifyResult,
        call: impl FnOnce(&mut ManagedHost, &str, &Base, &VerifyResult) -> io::Result<Result<(u64, Option<u64>), RpcError>>,
    ) -> Result<Receipt, RpcError> {
        let attempt = (|| -> io::Result<Receipt> {
            let note = format!("managed:{id}");
            #[cfg(feature = "bench-managed")]
            let start = Instant::now();
            let outcome = call(host, &note, &base, &checked)?;
            #[cfg(feature = "bench-managed")]
            eprintln!("bench host_ns {}", start.elapsed().as_nanos());
            let commits = host.commits()?;
            let proof = recovery::evidence(&commits, &note, base.commit_id, &base.ir_hash, &checked.ir_hash, &checked.added_caps)?;
            let receipt = match (outcome, proof) {
                (Ok((generation, commit_id)), Some(c)) if generation == c.generation && commit_id.is_none_or(|id| id == c.commit_id) =>
                    Receipt::Committed { proposal_id: id.clone(), commit_id: c.commit_id, generation: c.generation },
                (Err(error), None) if error.details.get("indeterminate") != Some(&Value::Bool(true)) =>
                    Receipt::Failed { proposal_id: id.clone(), error: self.scrub(error) },
                _ => return Err(io::Error::other("private host reply does not confirm the journal outcome")),
            };
            host.ledger().finish(receipt.clone())?;
            Ok(receipt)
        })();
        match attempt {
            Ok(receipt) => Ok(receipt),
            Err(e) => {
                eprintln!("zornd: dispatch of {id} needs exclusive recovery: {e}");
                host.interrupt_dispatch();
                Err(rpc("E_TRANSPORT", "dispatch outcome is not confirmed; query this proposal after recovery",
                    details(json!({"status": host.status(), "reason": "dispatch_unresolved", "proposal_id": id}))))
            }
        }
    }

    /// Asks the main thread for an explicit restart and waits for its outcome.
    fn restart(&self) -> ServiceStatus {
        let mut r = self.restarts.lock().unwrap_or_else(|p| p.into_inner());
        r.requested += 1;
        let ticket = r.requested;
        while r.completed < ticket {
            r = self.restarted.wait(r).unwrap_or_else(|p| p.into_inner());
        }
        r.status
    }

    /// Main thread: supervision and requested restarts, the only places a host is launched.
    fn supervise(&self) -> ServiceStatus {
        let pending = {
            let r = self.restarts.lock().unwrap_or_else(|p| p.into_inner());
            (r.requested > r.completed).then_some(r.requested)
        };
        let mut guard = self.lock();
        let Some(host) = guard.as_mut() else { return ServiceStatus::Recovering };
        let launch = if pending.is_some() {
            host.begin_restart().map(Some)
        } else {
            host.begin_poll(Instant::now())
        };
        let result = match launch {
            Ok(Some(launch)) => {
                drop(guard);
                let result = launch.run();
                guard = self.lock();
                guard.as_mut().expect("the supervisor owns the host").finish_launch(result, Instant::now())
            }
            Ok(None) => Ok(()),
            Err(e) => Err(e),
        };
        if let Err(e) = result { eprintln!("zornd: host supervision: {e}"); }
        let host = guard.as_ref().expect("the supervisor owns the host");
        if !self.wire3() && host.wire3_ready(self.worker_negotiated) {
            self.public_wire3.store(true, Ordering::Release);
        }
        let status = host.status();
        drop(guard);
        if let Some(ticket) = pending {
            let mut r = self.restarts.lock().unwrap_or_else(|p| p.into_inner());
            r.completed = ticket;
            r.status = status;
            self.restarted.notify_all();
        }
        status
    }

    pub fn operator(&self, method: OperatorMethod) -> Reply {
        let mut guard = self.lock();
        let host = guard.as_mut().ok_or_else(|| busy(ServiceStatus::Recovering, "shutting_down"))?;
        let result = match method {
            OperatorMethod::Review(p) => OperatorResult::Review(host.ledger().review(&p.proposal_id).map_err(|e| {
                if self.wire3_backend && e.kind() == io::ErrorKind::FileTooLarge { protocol_version(&[3]) }
                else { ledger_error(e) }
            })?),
            OperatorMethod::Approve(p) if self.wire3_backend => {
                drop(guard);
                return Ok(Success::Operator(OperatorResult::Approve(self.approve3(&p.proposal_id, None)?)));
            }
            OperatorMethod::Approve(p) => {
                let receipt = host.ledger().proposal(&p.proposal_id).map_err(ledger_error)?;
                if matches!(receipt, Receipt::Pending { .. }) {
                    let review = host.ledger().review(&p.proposal_id).map_err(ledger_error)?;
                    drop(guard);
                    return Ok(Success::Operator(OperatorResult::Approve(self.approve(&p.proposal_id, review)?)));
                }
                OperatorResult::Approve(receipt.clone())
            }
            OperatorMethod::Deny(p) => OperatorResult::Deny(Self::deny(host, &p.proposal_id)?),
            OperatorMethod::Checkpoint(_) if self.wire3_backend => return Err(protocol_version(&[3])),
            OperatorMethod::Checkpoint(_) => OperatorResult::Checkpoint(
                self.operator_mutation(host, "checkpoint", ManagedHost::checkpoint)?),
            OperatorMethod::Resume(_) => OperatorResult::Resume(
                self.operator_mutation(host, "resume", ManagedHost::resume)?),
            OperatorMethod::Restart(_) => {
                drop(guard);
                return Ok(Success::Operator(OperatorResult::Restart(RestartResult { status: self.restart() })));
            }
        };
        Ok(Success::Operator(result))
    }

    /// Serves one stream, one request at a time. A framing error ends the stream.
    ///
    /// On a wire 3 deployment the first frame selects the stream's version: `negotiate` picks from
    /// [3, 2], an ordinary `v:2` request selects wire 2. After that a frame at another version or a
    /// second negotiation is refused and closes the stream.
    pub fn serve(&self, endpoint: Endpoint, stream: UnixStream) {
        let _ = stream.set_write_timeout(Some(STREAM_TIMEOUT));
        let Ok(mut writer) = stream.try_clone() else { return };
        let mut reader = BufReader::new(stream);
        let mut first = true;
        loop {
            let line = match wire::read_request_line(&mut reader) {
                Ok(Some(line)) => line,
                Ok(None) => return,
                Err(e) => {
                    let error = RpcError::with_reason("E_BAD_REQUEST", &e.to_string(), "invalid_line");
                    let _ = writer.write_all(&anonymous_error(&error));
                    return;
                }
            };
            if self.wire3() {
                let head = head(&line);
                if first && head.as_ref().is_none_or(|(v, m)| *v != wire::VERSION || m == "negotiate") {
                    let mut negotiation = Negotiation::new(PUBLIC_VERSIONS, wire::RESPONSE_FRAME_LIMIT);
                    match negotiation.accept(&line) {
                        Incoming::Reply(frame) => {
                            if writer.write_all(&frame).is_err() { return; }
                            if negotiation.selected() == Some(wire::VERSION3) {
                                return self.serve3(endpoint, reader, writer, negotiation);
                            }
                            first = false;
                            continue;
                        }
                        Incoming::Close(frame) => {
                            if let Some(frame) = frame { let _ = writer.write_all(&frame); }
                            return;
                        }
                        Incoming::Request { .. } => unreachable!("no request precedes version selection"),
                    }
                }
                if head.is_some_and(|(v, m)| v != wire::VERSION || m == "negotiate") {
                    // Wire 2 is selected for this stream.
                    let id = serde_json::from_slice::<Value>(&line).ok()
                        .and_then(|frame| frame.get("id").and_then(Value::as_str).map(str::to_owned));
                    let error = protocol_version(&[wire::VERSION]);
                    let frame = match id {
                        Some(id) => wire::encode_reply(&id, &Err(error)).unwrap_or_default(),
                        None => anonymous_error(&error),
                    };
                    let _ = writer.write_all(&frame);
                    return;
                }
            }
            first = false;
            let frame = match Request::decode(endpoint, &line) {
                Ok(request) => {
                    let reply = match request.method {
                        wire::Method::Agent(m) => self.agent(m),
                        wire::Method::Operator(m) => self.operator(m),
                    };
                    wire::encode_reply(&request.id, &reply)
                }
                Err(e) => match e.id {
                    Some(id) => wire::encode_reply(&id, &Err(e.error)),
                    None => Ok(anonymous_error(&e.error)),
                },
            };
            match frame {
                Ok(frame) if writer.write_all(&frame).is_ok() => (),
                _ => return,
            }
        }
    }

    /// The rest of a stream that negotiated wire 3. One request at a time: the next frame is not
    /// read before the reply to this one is written, so a client cannot queue work ahead of it.
    fn serve3(&self, endpoint: Endpoint, mut reader: BufReader<UnixStream>, mut writer: UnixStream, mut negotiation: Negotiation) {
        loop {
            // A frame without a trustworthy correlation ID closes the stream.
            let Ok(Some(line)) = transfer::read_request(&mut reader) else { return };
            let frame = match negotiation.accept(&line) {
                Incoming::Request { id, method, params } => {
                    let reply = Method3::decode(endpoint, &method, params.get())
                        .and_then(|m| self.dispatch3(endpoint, m))
                        .map_err(|e| self.scrub(e));
                    match wire::encode_reply3(&id, &reply) {
                        Ok(frame) => frame,
                        Err(_) => return,
                    }
                }
                Incoming::Reply(frame) => frame,
                Incoming::Close(frame) => {
                    if let Some(frame) = frame { let _ = writer.write_all(&frame); }
                    return;
                }
            };
            if writer.write_all(&frame).is_err() { return; }
        }
    }
}

fn anonymous_error(error: &RpcError) -> Vec<u8> {
    let mut frame = serde_json::to_vec(&json!({"v": wire::VERSION, "id": null, "ok": false, "error": error}))
        .expect("an error frame serializes");
    frame.push(b'\n');
    frame
}

fn facts(built: &Built) -> Result<VerifyResult, RpcError> {
    #[derive(Deserialize)]
    struct Facts { ir_hash: Hash, added_caps: Vec<String> }
    let f: Facts = serde_json::from_value(built.facts.clone()).map_err(|e| {
        rpc("E_CC_FAILED", format!("the build worker returned invalid facts: {e}"), details(json!({"reason": "isolation_unavailable"})))
    })?;
    Ok(VerifyResult { ir_hash: f.ir_hash, added_caps: f.added_caps })
}

fn bundle_binary(bundle: &Path) -> io::Result<PathBuf> {
    #[derive(Deserialize)]
    struct Manifest { binary: String }
    let manifest: Manifest = serde_json::from_slice(&fs::read(bundle.join("manifest.json"))?)?;
    if manifest.binary.contains('/') || manifest.binary.starts_with('.') {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "manifest names a binary outside its bundle"));
    }
    Ok(bundle.join(manifest.binary))
}

/// Builds and checks the operator's seed in the confined worker.
fn seed(daemon: &Daemon, config: &Config, path: &Path) -> Result<(Seed, Bundle), Failure> {
    use std::io::Read;
    let file = fs::File::open(path).map_err(|e| Failure::io(path, "open", &e))?;
    let mut source = Vec::new();
    file.take(wire::RESPONSE_FRAME_LIMIT as u64 + 1).read_to_end(&mut source).map_err(|e| Failure::io(path, "read", &e))?;
    if source.len() > wire::RESPONSE_FRAME_LIMIT {
        return Err(Failure::new(crate::output::EXIT_DIAGNOSTICS, "E_CC_FAILED",
            "seed source exceeds the build job input limit", json!({"reason": "build_limit"})));
    }
    let source = String::from_utf8(source).map_err(|e| Failure::io(path, "read", &io::Error::other(e.utf8_error())))?;
    let grants = config.grants.clone().unwrap_or_default();
    let bundle = Bundle(daemon.bundle_path());
    let built = daemon.build(&Job::Seed { source, granted: grants.clone() }, Some(&bundle.0))
        .map_err(|(exit, e)| Failure::new(exit, e.code, e.message, Value::Object(e.details)))?;
    #[derive(Deserialize)]
    struct Facts { cell: String, ir_hash: Hash }
    let facts: Facts = serde_json::from_value(built.facts.clone())
        .map_err(|e| Failure::internal(format!("the build worker returned invalid seed facts: {e}")))?;
    if facts.cell != config.cell {
        return Err(Failure::new(EXIT_REFUSED, "E_CELL_MISMATCH", "the seed defines a different cell than --cell",
            json!({"expected": config.cell, "actual": facts.cell})));
    }
    let binary = bundle_binary(&bundle.0).map_err(|e| Failure::io(&bundle.0, "read", &e))?;
    let identity = Identity {
        cell: facts.cell, seed_hash: facts.ir_hash, seed_grants: grants, seed_source_length: None, seed_source_hash: None,
    };
    Ok((Seed { identity, binary }, bundle))
}

fn seed3(daemon: &Daemon, config: &Config, path: &Path) -> Result<NativeSeed, Failure> {
    let budget = daemon.profile.limits.scratch.min(daemon.transfers.budgets().storage);
    let staging = daemon.builds.join("initial.zorn");
    let (source, descriptor) = transfer::stage_local(path, &staging, budget).map_err(|e| {
        if e.kind() == io::ErrorKind::FileTooLarge {
            Failure::new(crate::output::EXIT_DIAGNOSTICS, "E_CC_FAILED",
                "seed source exceeds the build job input budget", json!({"reason": "build_limit", "limit": "scratch"}))
        } else {
            Failure::io(path, "stage", &e)
        }
    })?;
    fs::remove_file(&staging).map_err(|e| Failure::io(&staging, "unlink", &e))?;
    transfer::validate_file(&source, &descriptor, Kind::Text).map_err(|e| {
        let e = transfer_error(e);
        Failure::new(EXIT_REFUSED, e.code, e.message, Value::Object(e.details))
    })?;
    let reserve = |bytes| daemon.transfers.admit(bytes).map_err(|e| {
        let e = transfer_error(e);
        Failure::new(EXIT_REFUSED, e.code, e.message, Value::Object(e.details))
    });
    let _source_reservation = reserve(descriptor.length)?;
    let _native_reservation = reserve(daemon.profile.limits.scratch)?;
    let grants = config.grants.clone().unwrap_or_default();
    let built = daemon.build3(JobInput::Seed { seed: (&source, &descriptor) }, &grants, Some(&daemon.builds))
        .map_err(|(exit, e)| Failure::new(exit, e.code, e.message, Value::Object(e.details)))?;
    if built.checked.cell != config.cell {
        return Err(Failure::new(EXIT_REFUSED, "E_CELL_MISMATCH", "the seed defines a different cell than --cell",
            json!({"expected": config.cell, "actual": built.checked.cell})));
    }
    let (native, artifact) = built.native.ok_or_else(|| Failure::internal("the seed worker returned no native object"))?;
    let identity = Identity {
        cell: built.checked.cell, seed_hash: built.checked.ir_hash, seed_grants: grants,
        seed_source_length: Some(descriptor.length), seed_source_hash: Some(descriptor.sha256),
    };
    Ok(NativeSeed { identity, source: Arc::new(source), native: Arc::new(native), artifact })
}

/// Trusted operator environment. The legacy release profile keeps its original limits.
/// Scratch and transfer limits are bytes; the wall deadline is milliseconds.
fn operator_budget(name: &str, default: u64) -> Result<u64, Failure> {
    match std::env::var(name) {
        Err(std::env::VarError::NotPresent) => Ok(default),
        value => value.ok().and_then(|v| v.parse().ok()).filter(|n| *n != 0)
            .ok_or_else(|| Failure::usage(format!("{name} must be a positive integer"), USAGE)),
    }
}

fn wire3_limits(profile: &mut Profile) -> Result<(), Failure> {
    profile.limits.address_space = operator_budget("ZORN_MANAGED_JOB_MEMORY", profile.limits.address_space)?;
    profile.limits.scratch = operator_budget("ZORN_MANAGED_JOB_SCRATCH", profile.limits.scratch)?;
    profile.limits.wall = Duration::from_millis(operator_budget("ZORN_MANAGED_JOB_WALL_MS", 60_000)?);
    Ok(())
}

struct SocketPath<'a>(&'a Path);

impl Drop for SocketPath<'_> {
    fn drop(&mut self) { let _ = fs::remove_file(self.0); }
}

fn bind_operator(path: &Path) -> Result<(UnixListener, SocketPath<'_>), Failure> {
    let refuse = |code: &str, message: String| Failure::new(EXIT_REFUSED, code, message, json!({}));
    if path.as_os_str().len() > SOCKET_PATH_MAX {
        return Err(Failure::new(EXIT_USAGE, "E_USAGE",
            "the operator socket path must be shorter than 108 bytes (UNIX_PATH_MAX); use a shorter --runtime-dir", json!({})));
    }
    match fs::symlink_metadata(path) {
        Ok(m) if !m.file_type().is_socket() => {
            return Err(refuse("E_IO", "the runtime directory holds a non-socket operator.sock".into()));
        }
        Ok(_) => match UnixStream::connect(path) {
            Ok(_) => return Err(refuse("E_STORE_LOCKED", "another daemon serves this runtime directory".into())),
            Err(e) if e.kind() == io::ErrorKind::ConnectionRefused =>
                fs::remove_file(path).map_err(|e| Failure::io(path, "remove", &e))?,
            Err(e) => return Err(Failure::io(path, "connect", &e)),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(Failure::io(path, "inspect", &e)),
    }
    let listener = UnixListener::bind(path).map_err(|e| Failure::io(path, "bind", &e))?;
    let socket = SocketPath(path);
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(|e| Failure::io(path, "chmod", &e))?;
    Ok((listener, socket))
}

fn peer_uid(stream: &UnixStream) -> Option<libc::uid_t> {
    let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
    let mut size = size_of::<libc::ucred>() as libc::socklen_t;
    let rc = unsafe { libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut cred).cast(), &mut size) };
    (rc == 0).then_some(cred.uid)
}

/// Runs the daemon until SIGTERM or SIGINT. Errors before the ready line are returned.
pub fn run(config: Config, mut tools: Tools) -> Result<(), Failure> {
    let agent = agent_stream(config.agent_fd)?;
    let wire3 = match std::env::var("ZORN_MANAGED_WIRE").as_deref() {
        Ok("3") => true,
        Ok("2") | Err(std::env::VarError::NotPresent) => false,
        _ => return Err(Failure::usage("ZORN_MANAGED_WIRE must be 2 or 3", USAGE)),
    };
    for sig in [libc::SIGTERM, libc::SIGINT] {
        unsafe { libc::signal(sig, on_signal as *const () as libc::sighandler_t) };
    }
    private_dir(&config.runtime).map_err(|e| Failure::io(&config.runtime, "create", &e))?;
    let runtime = fs::canonicalize(&config.runtime).map_err(|e| Failure::io(&config.runtime, "resolve", &e))?;
    let runtime_lock = fs::File::open(&runtime).map_err(|e| Failure::io(&runtime, "open", &e))?;
    runtime_lock.try_lock().map_err(|e| {
        let e = io::Error::from(e);
        if e.kind() == io::ErrorKind::WouldBlock {
            Failure::new(EXIT_REFUSED, "E_STORE_LOCKED", "another daemon owns this runtime directory", json!({}))
        } else {
            Failure::io(&runtime, "lock", &e)
        }
    })?;
    let socket = runtime.join(OPERATOR_SOCKET);
    let (listener, _socket) = bind_operator(&socket)?;
    let builds = runtime.join(BUILDS);
    if config.initial.is_some() {
        private_dir(&config.store).map_err(|e| Failure::io(&config.store, "create", &e))?;
    }
    let store = fs::canonicalize(&config.store).map_err(|e| store_failure(e, "open"))?;
    if store == runtime || store.starts_with(&builds) {
        return Err(Failure::usage("the store must be outside the daemon's runtime scratch", USAGE));
    }
    let initial = config.initial.as_ref().map(|path| {
        fs::canonicalize(path).map_err(|e| Failure::io(path, "resolve", &e))
    }).transpose()?;
    if initial.as_ref().is_some_and(|path| path.starts_with(&builds)) {
        return Err(Failure::usage("the seed must be outside the daemon's runtime scratch", USAGE));
    }
    // Only the runtime owner may reclaim builds left by a previous daemon.
    match fs::remove_dir_all(&builds) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(Failure::io(&builds, "remove", &e)),
    }
    private_dir(&builds).map_err(|e| Failure::io(&builds, "create", &e))?;
    let private = vec![runtime.display().to_string(), store.display().to_string()];
    let mut excluded = vec![store.clone(), runtime.clone()];
    if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) { excluded.push(PathBuf::from(home)); }
    if wire3 { wire3_limits(&mut tools.profile)?; }
    {
        let refs: Vec<&Path> = excluded.iter().map(PathBuf::as_path).collect();
        tools.profile.validate_for_wire(&refs, wire3)?;
    }
    let mut budgets = Budgets::default();
    budgets.storage = operator_budget("ZORN_MANAGED_TRANSFER_STORAGE", budgets.storage)?;
    let transfers = TransferStore::open(&runtime.join(TRANSFERS), budgets)
        .map_err(|e| Failure::io(runtime.join(TRANSFERS), "create", &e))?;
    let cache = compiler_cache(&runtime, &store, &runtime_lock);
    let mut daemon = Daemon::new(config.cell.clone(), tools.profile, excluded, builds, cache, private, transfers);
    let mut seed_bundle = None;
    let host = if wire3 {
        let seed = initial.as_ref().map(|path| seed3(&daemon, &config, path)).transpose()?;
        ManagedHost::open_wire3(&tools.host, &store, &runtime, &config.cell, seed, Instant::now)
    } else {
        let seed = initial.as_ref().map(|path| seed(&daemon, &config, path)).transpose()?
            .map(|(seed, bundle)| {
                seed_bundle = Some(bundle);
                seed
            });
        ManagedHost::open(&tools.host, &store, &runtime, &config.cell, seed, Instant::now)
    }.map_err(|e| store_failure(e, if config.initial.is_some() { "bootstrap" } else { "reopen" }))?;
    let status = host.status();
    // A recovering legacy bootstrap still needs the file until the host publishes its root.
    if status == ServiceStatus::Ready { drop(seed_bundle.take()); }
    if host.uses_wire3() && !(wire3 && initial.is_some()) {
        if !wire3 { wire3_limits(&mut daemon.profile)?; }
        let excluded: Vec<&Path> = daemon.excluded.iter().map(PathBuf::as_path).collect();
        managed_build::probe_wire3(&daemon.profile, &excluded).map_err(|r| r.failure)?;
    }
    let worker_negotiated = host.uses_wire3();
    daemon.install(host, worker_negotiated);
    let daemon = Arc::new(daemon);
    let ready = json!({"ready": true, "pid": std::process::id(), "cell": config.cell, "status": status,
        "operator_socket": socket});
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{ready}").and_then(|_| out.flush());
    drop(out);

    {
        let daemon = Arc::clone(&daemon);
        std::thread::spawn(move || daemon.serve(Endpoint::Agent, agent));
    }
    {
        let daemon = Arc::clone(&daemon);
        std::thread::spawn(move || {
            let uid = unsafe { libc::geteuid() };
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                if peer_uid(&stream) != Some(uid) { continue; }
                if daemon.operators.fetch_add(1, Ordering::SeqCst) >= OPERATOR_STREAMS {
                    daemon.operators.fetch_sub(1, Ordering::SeqCst);
                    let busy = busy(ServiceStatus::Ready, "too_many_operator_streams");
                    let mut stream = stream;
                    let _ = stream.write_all(&anonymous_error(&busy));
                    continue;
                }
                let daemon = Arc::clone(&daemon);
                std::thread::spawn(move || {
                    daemon.serve(Endpoint::Operator, stream);
                    daemon.operators.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
    }
    while !SHUTDOWN.load(Ordering::SeqCst) {
        std::thread::sleep(MONITOR);
        if daemon.supervise() == ServiceStatus::Ready { drop(seed_bundle.take()); }
        daemon.transfers.sweep();
    }
    // Stop the private writer and reap it before the store lock is released.
    let host = daemon.lock().take();
    drop(host);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::Scratch;

    #[test]
    fn compiler_cache_stays_outside_the_store() {
        let scratch = Scratch::new("managed-cache-location").unwrap();
        let runtime = scratch.0.join("runtime");
        private_dir(&runtime).unwrap();
        let handle = fs::File::open(&runtime).unwrap();
        if reuse_store::enabled() {
            assert!(compiler_cache(&runtime, &scratch.0.join("store"), &handle).is_some());
        }
        assert!(compiler_cache(&runtime, &scratch.0, &handle).is_none());
        assert!(compiler_cache(&runtime, &runtime.join(COMPILER_CACHE).join("store"), &handle).is_none());
    }
}
