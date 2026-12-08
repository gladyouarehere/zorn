//! Single-owner lifecycle of the private v1 child. The daemon serializes these methods
//! with proposal dispatch; no agent request selects a host, native path, grant or limit.

mod rpc;
pub use rpc::{CheckpointBrief, CommitFact, PatchCommitted, PatchOutcome, SeedInstalled, SourceOpened};

#[path = "managed_recovery.rs"]
pub(crate) mod recovery;

use crate::managed_ledger::{Identity, Ledger, RestartEvent};
use crate::managed_transfer::{Artifact, Kind, TransferId, validate_file};
use crate::navigation_index::Base as NavigationBase;
use crate::managed_wire::{read_response_line, CheckpointResult, Hash, InspectResult, ResumeResult, RpcError, ServiceStatus, SkippedExec, SourceResult, StateParams, StateResult, VerifyResult, SOURCE_LIMIT};
use rpc::{DeadlineStream, Rpc};
use serde::{Deserialize, Deserializer};
use std::fs::{self, DirBuilder};
use std::io::{self, BufReader};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const RETRY: [Duration; 3] = [Duration::from_millis(100), Duration::from_secs(1), Duration::from_secs(5)];
const HEALTHY: Duration = Duration::from_secs(60);

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Operator-side result of a successful managed seed build, in the builder's private
/// output directory. A manifest is a consistency check, not authentication of a native file.
#[derive(Clone, Debug)]
pub struct Seed {
    pub identity: Identity,
    pub binary: PathBuf,
}

impl Seed {
    fn validate(&self) -> io::Result<()> {
        #[derive(Deserialize)]
        struct Manifest { cell_name: String, ir_hash: String, caps: Vec<String>, binary: String, base_ir_hash: Option<String> }
        let dir = self.binary.parent().ok_or_else(|| invalid("missing seed bundle"))?;
        let manifest: Manifest = serde_json::from_reader(fs::File::open(dir.join("manifest.json"))?)?;
        if manifest.cell_name != self.identity.cell || manifest.ir_hash != self.identity.seed_hash.as_str()
            || manifest.base_ir_hash.is_some() || self.binary.file_name().and_then(|n| n.to_str()) != Some(&manifest.binary)
            || !manifest.caps.iter().all(|cap| self.identity.seed_grants.contains(cap))
            || fs::metadata(dir.join("source.zorn"))?.len() > SOURCE_LIMIT as u64
        {
            return Err(invalid("seed does not match verified build"));
        }
        Ok(())
    }
}

/// Operator-side result of a successful wire 3 seed job: the qualified native object the
/// worker returned (an unlinked private file, `managed_build::run_wire3`) and the identity that
/// binds the exact seed bytes. No path names the object.
#[derive(Clone, Debug)]
pub struct NativeSeed {
    pub identity: Identity,
    pub source: std::sync::Arc<fs::File>,
    pub native: std::sync::Arc<fs::File>,
    pub artifact: Artifact,
}

impl NativeSeed {
    /// Check the object whole against its descriptor before it is offered to the host.
    fn open(&self) -> io::Result<&fs::File> {
        let file = &*self.native;
        if !file.metadata()?.is_file() {
            return Err(invalid("seed object is not a regular file"));
        }
        validate_file(file, &self.artifact, Kind::Binary).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let mut magic = [0u8; 4];
        std::os::unix::fs::FileExt::read_exact_at(file, &mut magic, 0)?;
        if &magic != b"\x7fELF" {
            return Err(invalid("seed object is not a native cell"));
        }
        Ok(file)
    }

    fn validate(&self, cell: &str) -> io::Result<()> {
        let id = &self.identity;
        if id.cell != cell || id.seed_grants.iter().any(|g| g.contains(','))
            || id.seed_source_length.is_none() || id.seed_source_hash.is_none()
        {
            return Err(invalid("wrong wire 3 seed cell, grant or descriptor"));
        }
        self.open().map(drop)
    }
}

fn private_dir(path: &Path) -> io::Result<()> {
    match DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let m = fs::symlink_metadata(path)?;
            if m.is_dir() && m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o7777 == 0o700 {
                Ok(())
            } else {
                Err(io::Error::new(io::ErrorKind::PermissionDenied, "expected operator-private directory"))
            }
        }
        Err(e) => Err(e),
    }
}

// Own the process immediately after spawn, including all failed handshake paths. Drop
// this guard before releasing the ledger lock: absence is never evidence with a live writer.
struct Writer(Child, PathBuf);
impl Drop for Writer {
    fn drop(&mut self) {
        let _ = self.0.kill();
        if self.0.wait().is_ok() {
            let _ = fs::remove_dir_all(&self.1);
        }
    }
}

struct Running {
    writer: Writer,
    rpc: Rpc,
    since: Instant,
    restored_tick: Option<u64>,
    skipped_exec: Option<Vec<SkippedExec>>,
}

enum Phase { Ready(Running), Waiting(Instant), Latched, Quiesced }

pub struct ManagedHost {
    phase: Phase,
    ledger: Ledger,
    host: PathBuf,
    store: PathBuf,
    runtime: PathBuf,
    seed: Option<Seed>,
    native_seed: Option<NativeSeed>,
    /// Negotiate private wire 3 with every host this instance launches (§8.5.1 A87).
    wire3: bool,
    /// Random per instance; with `launches` it names each host incarnation (§8.8.3 `target`).
    instance: TransferId,
    /// Hosts this instance has installed as ready.
    launches: u64,
}

#[derive(Deserialize)]
struct Ready {
    ready: bool,
    pid: u32,
    cell_name: String,
    store: StoreReport,
    #[serde(default, rename = "socket", deserialize_with = "reject_listener")]
    _socket: (),
}

fn reject_listener<'de, D: Deserializer<'de>>(_: D) -> Result<(), D::Error> {
    Err(serde::de::Error::custom("managed host advertised a listener"))
}

#[derive(Deserialize)]
struct StoreReport {
    dir: PathBuf,
    new: bool,
    restored: bool,
    reinitialized: bool,
    commit_id: u64,
    #[serde(rename = "gen")]
    generation: u64,
    tick: u64,
    skipped_exec: Vec<SkippedExec>,
}

/// Launch snapshots only the authorization it needs; the daemon can serve ledger
/// reads while the main thread recovers the private host.
pub(crate) struct Launch {
    host: PathBuf,
    store: PathBuf,
    runtime: PathBuf,
    seed: Option<Seed>,
    native_seed: Option<NativeSeed>,
    wire3: bool,
    identity: Identity,
    root: Option<u64>,
    committed: Option<Acknowledged>,
    dispatching: bool,
}

struct Acknowledged {
    proposal_id: Hash,
    commit_id: u64,
    generation: u64,
    base_commit: u64,
    base_ir_hash: Hash,
    checked: VerifyResult,
}

pub(crate) struct Launched {
    running: Running,
    root: u64,
    commits: Vec<CommitFact>,
}

impl ManagedHost {
    /// `now` is the event loop's monotonic clock, never a remote timestamp. Nothing
    /// from a previous daemon's clock counts towards the healthy interval.
    pub fn open(host: &Path, root: &Path, runtime: &Path, cell: &str, seed: Option<Seed>, now: impl Fn() -> Instant) -> io::Result<Self> {
        if seed.as_ref().is_some_and(|s| s.identity.cell != cell || s.identity.seed_grants.iter().any(|g| g.contains(','))) {
            return Err(invalid("wrong seed cell or grant"));
        }
        if let Some(s) = &seed { s.validate()?; private_dir(root)?; }
        let ledger = match &seed {
            Some(s) => Ledger::bootstrap(root, s.identity.clone())?,
            None => Ledger::reopen(root, cell)?,
        };
        let wire3 = ledger.transfer_contract();
        Self::start(host, root, runtime, ledger, seed, None, wire3, now)
    }

    /// Like [`ManagedHost::open`], but every launched host must negotiate private wire 3. A
    /// fresh store is bootstrapped with the `transfer_contract` marker before its identity and
    /// receives its seed over a sealed code transfer (`--await-seed`, `install_seed`). A legacy
    /// store is upgraded under the owner lock only after its bootstrap and any uncertain
    /// dispatch have been reconciled. A host that cannot negotiate wire 3 fails startup.
    pub fn open_wire3(host: &Path, root: &Path, runtime: &Path, cell: &str, seed: Option<NativeSeed>,
        now: impl Fn() -> Instant) -> io::Result<Self>
    {
        if let Some(s) = &seed { s.validate(cell)?; private_dir(root)?; }
        let ledger = match &seed {
            Some(s) => Ledger::bootstrap_wire3(root, s.identity.clone(), &s.source)?,
            None => Ledger::reopen(root, cell)?,
        };
        Self::start(host, root, runtime, ledger, None, seed, true, now)
    }

    #[allow(clippy::too_many_arguments)]
    fn start(host: &Path, root: &Path, runtime: &Path, ledger: Ledger, seed: Option<Seed>, native_seed: Option<NativeSeed>,
        wire3: bool, now: impl Fn() -> Instant) -> io::Result<Self>
    {
        private_dir(runtime)?;
        let mut this = Self {
            phase: Phase::Quiesced, ledger, host: fs::canonicalize(host)?,
            store: fs::canonicalize(root)?.join("cell"), runtime: fs::canonicalize(runtime)?, seed, native_seed, wire3,
            instance: crate::managed_transfer::new_transfer_id()?, launches: 0,
        };
        let budget = this.ledger.restart_budget()?;
        if budget.crash_loop {
            this.phase = Phase::Latched;
        } else if budget.attempts != 0 || this.ledger.first_backoff() {
            let _ = this.schedule(now());
        } else {
            // Refuse inconsistent operator inputs before spawning, but keep a
            // durable dispatch queryable when its host evidence is unavailable.
            let launch = this.launch_plan()?;
            let result = match launch.anchor() {
                Ok(anchor) => launch.start(anchor),
                Err(e) if launch.dispatching => Err(e),
                Err(e) => return Err(e),
            };
            // No downgrade and no retry loop for a host that cannot speak wire 3.
            if let Err(e) = &result && e.kind() == io::ErrorKind::Unsupported {
                return Err(io::Error::new(e.kind(), e.to_string()));
            }
            let _ = this.finish_launch(result, now());
        }
        Ok(this)
    }

    fn launch_plan(&self) -> io::Result<Launch> {
        let committed = self.ledger.latest_committed().map(|(id, commit_id, generation)| {
            let (base_commit, base_ir_hash, checked) = self.ledger.intent_facts(id)?;
            Ok::<_, io::Error>(Acknowledged { proposal_id: id.clone(), commit_id, generation,
                base_commit, base_ir_hash: base_ir_hash.clone(), checked: checked.clone() })
        }).transpose()?;
        Ok(Launch {
            host: self.host.clone(), store: self.store.clone(), runtime: self.runtime.clone(),
            seed: self.seed.clone(), native_seed: self.native_seed.clone(), wire3: self.wire3,
            identity: self.ledger.identity().clone(),
            root: self.ledger.root_commit(), committed,
            dispatching: self.ledger.dispatching()?.is_some(),
        })
    }

    pub(crate) fn finish_launch(&mut self, result: io::Result<Launched>, now: Instant) -> io::Result<()> {
        let install = result.and_then(|mut launched| {
            if self.ledger.root_commit().is_none() {
                self.ledger.acknowledge_root(launched.root)?;
            }
            if !launched.commits.is_empty() {
                recovery::reconcile(&mut self.ledger, &launched.commits)?;
            }
            // Bootstrap and any uncertain dispatch are now reconciled under the owner lock.
            if self.wire3 && !self.ledger.transfer_contract() {
                self.ledger.enable_transfer_contract()?;
            }
            launched.running.since = now;
            self.seed = None;
            self.native_seed = None;
            self.phase = Phase::Ready(launched.running);
            self.launches += 1;
            Ok(())
        });
        if install.is_err() { self.schedule(now)?; }
        install
    }

    /// An inconclusive reply can leave the private stream open. Retire that writer
    /// even if it is responsive; only the monitor can start a replacement.
    pub(crate) fn interrupt_dispatch(&mut self) {
        let _ = self.schedule(Instant::now());
    }

    fn schedule(&mut self, now: Instant) -> io::Result<()> {
        self.phase = Phase::Quiesced; // reap before the next inspection of the store
        let b = self.ledger.restart_budget()?;
        // Without this first durable delay, repeatedly restarting the daemon before
        // its 100 ms timer fires would get an unlimited number of free launches.
        if b.attempts == 0 && !self.ledger.first_backoff() { self.ledger.arm_first_backoff()?; }
        self.phase = if b.crash_loop {
            Phase::Latched
        } else if let Some(&delay) = RETRY.get(usize::from(b.attempts)) {
            Phase::Waiting(now + delay)
        } else {
            self.ledger.record_restart(RestartEvent::Latch)?;
            Phase::Latched
        };
        Ok(())
    }

    pub(crate) fn begin_poll(&mut self, now: Instant) -> io::Result<Option<Launch>> {
        if self.ledger.is_uncertain() {
            self.phase = Phase::Quiesced;
            self.ledger.reopen_held()?;
        }
        match &mut self.phase {
            Phase::Ready(h) => {
                if h.writer.0.try_wait()?.is_some() || h.rpc.tainted().unwrap_or(true) {
                    self.schedule(now)?;
                } else if now.saturating_duration_since(h.since) >= HEALTHY && self.ledger.restart_budget()?.attempts != 0 {
                    if let Err(e) = self.ledger.record_restart(RestartEvent::HealthyReset) {
                        self.phase = Phase::Quiesced;
                        return Err(e);
                    }
                }
            }
            Phase::Waiting(at) if now >= *at => {
                self.phase = Phase::Quiesced;
                self.ledger.record_restart(RestartEvent::Attempt)?;
                return self.launch_plan().map(Some);
            }
            Phase::Quiesced => self.schedule(now)?,
            _ => (),
        }
        Ok(None)
    }

    pub fn poll(&mut self, now: impl Fn() -> Instant) -> io::Result<()> {
        if let Some(launch) = self.begin_poll(now())? {
            self.finish_launch(launch.run(), now())?;
        }
        Ok(())
    }

    pub(crate) fn begin_restart(&mut self) -> io::Result<Launch> {
        self.phase = Phase::Quiesced;
        if self.ledger.is_uncertain() { self.ledger.reopen_held()?; }
        self.ledger.record_restart(RestartEvent::OperatorReset)?;
        self.launch_plan()
    }

    pub fn operator_restart(&mut self, now: impl Fn() -> Instant) -> io::Result<()> {
        let launch = self.begin_restart()?;
        self.finish_launch(launch.run(), now())
    }

    pub fn pid(&self) -> Option<u32> {
        match &self.phase { Phase::Ready(h) => Some(h.writer.0.id()), _ => None }
    }

    pub fn status(&self) -> ServiceStatus {
        if self.ledger.is_uncertain() { return ServiceStatus::Recovering; }
        match &self.phase {
            Phase::Ready(h) if h.rpc.connected() => ServiceStatus::Ready,
            Phase::Latched => ServiceStatus::CrashLoop,
            _ => ServiceStatus::Recovering,
        }
    }

    pub(crate) fn uses_wire3(&self) -> bool { self.wire3 }
    pub(crate) fn store_root(&self) -> &Path { self.store.parent().expect("cell store has a root") }

    /// Public wire 3 may be offered only when this is true: the synced `transfer_contract`
    /// marker, a ready host that negotiated private wire 3, and a startup build worker that
    /// negotiated wire 3 (`worker_negotiated`, from the daemon's startup job).
    pub fn wire3_ready(&self, worker_negotiated: bool) -> bool {
        worker_negotiated && self.wire3 && !self.ledger.is_uncertain() && self.ledger.transfer_contract()
            && matches!(&self.phase, Phase::Ready(h) if h.rpc.wire3() && h.rpc.connected())
    }

    /// Whether launched hosts serve the canonical IR read navigation needs.
    pub fn ir_readable(&self) -> bool { true }

    /// All mutations and monitor recovery share this exclusive ledger.
    pub fn ledger(&mut self) -> &mut Ledger { &mut self.ledger }

    fn running(&mut self) -> io::Result<(&mut Running, &Path, &Identity)> {
        if self.ledger.is_uncertain() { return Err(busy()); }
        let Phase::Ready(h) = &mut self.phase else { return Err(busy()); };
        if !h.rpc.connected() { return Err(busy()); }
        Ok((h, &self.store, self.ledger.identity()))
    }

    pub fn inspect(&mut self) -> io::Result<InspectResult> {
        if let Ok((h, store, id)) = self.running() {
            let (mut result, tainted) = h.rpc.inspect(&id.cell, store, id)?;
            if !tainted {
                result.restored_tick = h.restored_tick;
                result.skipped_exec.clone_from(&h.skipped_exec);
                return Ok(result);
            }
            self.schedule(Instant::now())?;
        }
        Ok(InspectResult { cell: self.ledger.identity().cell.clone(), status: self.status(), host_status: None,
            last_fault: None, restored_tick: None, skipped_exec: None, commit_id: None, ir_hash: None, state_type_hash: None, granted: None })
    }

    pub fn source(&mut self) -> io::Result<SourceResult> {
        let (h, store, id) = self.running()?;
        h.rpc.source(&id.cell, store, id)
    }

    /// The published §8.8 base of the cell (§8.8.3): the verified durable head and this host
    /// incarnation's `target`, `m` and 32 hex digits that no other launch reuses.
    pub fn navigation_base(&mut self) -> io::Result<NavigationBase> {
        use sha2::{Digest, Sha256};
        let launch = self.launches;
        let digest = Sha256::new_with_prefix(format!("zorn.managed-target/1:{}:{launch}", self.instance));
        let target = format!("m{}", &format!("{:x}", digest.finalize())[..32]);
        let (h, store, id) = self.running()?;
        let (commit_id, generation, ir_hash) = h.rpc.published(&id.cell, store, id)?;
        Ok(NavigationBase { target, generation, ir_hash: ir_hash.to_string(), commit_id: Some(commit_id) })
    }

    /// The active generation's canonical IR, checked against `ir_hash` (§8.8.3). `Unsupported`
    /// on a private wire 3 link, which lists no IR read.
    pub fn source_ir(&mut self, ir_hash: &Hash) -> io::Result<Vec<u8>> {
        let (h, _, _) = self.running()?;
        h.rpc.source_ir(ir_hash)
    }

    pub fn checkpoint(&mut self) -> io::Result<Result<CheckpointResult, RpcError>> {
        let (h, _, _) = self.running()?;
        h.rpc.checkpoint()
    }

    /// Projected live state. A host error (bad path) or an oversized projection is an `RpcError`.
    pub fn state(&mut self, params: &StateParams) -> io::Result<Result<StateResult, RpcError>> {
        let (h, _, _) = self.running()?;
        h.rpc.state(params)
    }

    /// §7.5 invariant-checked resume of a parked or paused cell.
    pub fn resume(&mut self) -> io::Result<Result<ResumeResult, RpcError>> {
        let (h, _, _) = self.running()?;
        h.rpc.resume()
    }

    /// Sends one verified patch to the private host under the managed policy. The caller holds
    /// the mutation gate and has durably recorded the dispatch; `note` names the proposal
    /// and `added_caps` is its exact approved extension (empty when no approval is needed).
    pub fn patch(&mut self, so_path: &Path, ir_hash: &Hash, base_ir_hash: &Hash, note: &str, added_caps: &[String])
        -> io::Result<Result<PatchOutcome, RpcError>>
    {
        let (h, _, _) = self.running()?;
        h.rpc.patch(so_path, ir_hash, base_ir_hash, note, added_caps)
    }

    /// Wire 3: pin the active generation's canonical source, its commit, IR hash and grants.
    /// The caller downloads with [`ManagedHost::receive`] and must [`ManagedHost::transfer_close`].
    pub fn source_open(&mut self) -> io::Result<Result<SourceOpened, RpcError>> {
        let (h, _, _) = self.running()?;
        h.rpc.source_open()
    }

    pub(crate) fn source_open_ir(&mut self, commit_id: u64, ir_hash: &Hash) -> io::Result<Result<SourceOpened, RpcError>> {
        let (h, _, _) = self.running()?;
        h.rpc.source_open_ir(commit_id, ir_hash)
    }

    pub(crate) fn receive_ir(&mut self, transfer_id: &TransferId, artifact: &Artifact, dest: &fs::File)
        -> io::Result<Result<(), RpcError>>
    {
        let (h, _, _) = self.running()?;
        h.rpc.receive_ir(transfer_id, artifact, dest)
    }

    /// Wire 3: download a pinned object into a private file, validated whole.
    pub fn receive(&mut self, transfer_id: &TransferId, artifact: &Artifact, kind: Kind, dest: &fs::File)
        -> io::Result<Result<(), RpcError>>
    {
        let (h, _, _) = self.running()?;
        h.rpc.receive(transfer_id, artifact, kind, dest)
    }

    pub fn transfer_close(&mut self, transfer_id: &TransferId) -> io::Result<()> {
        let (h, _, _) = self.running()?;
        h.rpc.transfer_close(transfer_id)
    }

    /// Hold room for the host's reservation and outcome rows under the cell store quota.
    /// Release immediately before dispatch so the host remains the only writer of its journal.
    pub(crate) fn reserve_patch_records(&self) -> io::Result<fs::File> {
        let file = fs::OpenOptions::new().write(true).mode(0o600)
            .custom_flags(libc::O_TMPFILE).open(&self.store)?;
        // SAFETY: a valid descriptor for a newly allocated file.
        let rc = unsafe { libc::posix_fallocate(file.as_raw_fd(), 0, (2 * rpc::JOURNAL_LINE_LIMIT) as libc::off_t) };
        if rc != 0 { return Err(io::Error::from_raw_os_error(rc)); }
        Ok(file)
    }

    /// Wire 3: upload and seal a validated native candidate before the dispatch is recorded.
    pub fn prepare_code(&mut self, native: &fs::File, artifact: &Artifact) -> io::Result<Result<TransferId, RpcError>> {
        let (h, _, _) = self.running()?;
        h.rpc.upload_code(native, artifact)
    }

    /// Wire 3 dispatch of prepared code. The caller holds the mutation gate, has rechecked the
    /// exact base and authorization and durably recorded `dispatching`.
    #[allow(clippy::too_many_arguments)]
    pub fn patch_prepared(&mut self, transfer_id: &TransferId, proposal_id: &Hash, base_commit: u64, base_ir_hash: &Hash,
        ir_hash: &Hash, added_caps: &[String]) -> io::Result<Result<PatchCommitted, RpcError>>
    {
        let (h, _, _) = self.running()?;
        h.rpc.patch_wire3(transfer_id, proposal_id, base_commit, base_ir_hash, ir_hash, added_caps)
    }

    /// `checkpoint {}` without the private file path, on either link.
    pub fn checkpoint_brief(&mut self) -> io::Result<Result<CheckpointBrief, RpcError>> {
        let (h, _, _) = self.running()?;
        h.rpc.checkpoint_brief()
    }

    /// Verified host facts for live acknowledgement under the mutation gate.
    pub fn commits(&mut self) -> io::Result<Vec<CommitFact>> {
        let (h, store, id) = self.running()?;
        h.rpc.commits(&id.cell, store, id)
    }
}

impl Launch {
    fn anchor(&self) -> io::Result<Option<CommitFact>> {
        match rpc::preflight(&self.store, &self.identity)? {
            None if self.root.is_none() && (self.seed.is_some() || self.native_seed.is_some()) => Ok(None),
            None => Err(invalid("managed root missing or replaced")),
            Some(journal) => Ok(Some(self.validate_head(&journal)?.1.clone())),
        }
    }

    fn validate_head<'a>(&self, journal: &'a rpc::Journal) -> io::Result<(u64, &'a CommitFact)> {
        let mut history = journal.facts();
        let conflict = || invalid("managed host head disagrees with the control ledger");
        let root = history.clone().next().ok_or_else(conflict)?.commit_id;
        if self.root.is_some_and(|id| id != root) {
            return Err(invalid("managed root missing or replaced"));
        }
        let tip = history.next_back().ok_or_else(conflict)?;
        let expected = self.committed.as_ref().map_or(root, |c| c.commit_id);
        let acknowledged = if tip.commit_id == expected {
            tip
        } else if self.dispatching && tip.parent == Some(expected) {
            history.next_back().ok_or_else(conflict)?
        } else {
            return Err(conflict());
        };
        if let Some(intent) = &self.committed {
            let base = history.clone().next_back().ok_or_else(conflict)?;
            let delta = acknowledged.grants.iter().filter(|g| base.grants.binary_search(g).is_err());
            if (acknowledged.commit_id, acknowledged.generation) != (intent.commit_id, intent.generation)
                || acknowledged.note.strip_prefix("managed:") != Some(intent.proposal_id.as_str())
                || acknowledged.parent != Some(intent.base_commit)
                || base.commit_id != intent.base_commit
                || base.candidate_ir_hash != intent.base_ir_hash
                || acknowledged.candidate_ir_hash != intent.checked.ir_hash
                || !delta.eq(&intent.checked.added_caps)
                || history.any(|c| c.note == acknowledged.note)
            {
                return Err(conflict());
            }
        }
        Ok((root, tip))
    }

    pub(crate) fn run(self) -> io::Result<Launched> {
        let anchor = self.anchor()?;
        self.start(anchor)
    }

    fn start(&self, head: Option<CommitFact>) -> io::Result<Launched> {
        let identity = &self.identity;
        let (control, child_fd) = UnixStream::pair()?;
        let (ready, stdout) = UnixStream::pair()?;
        let mut ready = BufReader::new(DeadlineStream::new(ready, Duration::from_secs(60))?);
        let fd = child_fd.as_raw_fd();
        if fd < 3 { return Err(invalid("private control fd overlaps standard IO")); }
        let mut cmd = Command::new(&self.host);
        cmd.env_clear().stdin(Stdio::null()).stdout(Stdio::from(OwnedFd::from(stdout)))
            .arg("--control-fd").arg(fd.to_string()).arg("--socket-dir").arg(&self.runtime)
            .arg("--store").arg(&self.store).args(["--step-deadline-ms", "200", "--mem-limit", "67108864", "--on-fault", "park"]);
        if std::env::var("ZORN_PHASE_TRACE").as_deref() == Ok("1") { cmd.env("ZORN_PHASE_TRACE", "1"); }
        if let Some(h) = &head {
            cmd.args(["--restore", "--expect-cell", &identity.cell, "--grant", &h.grants.join(",")]);
        } else if self.wire3 {
            // The host negotiates and receives its initial code before creating the cell.
            self.native_seed.as_ref().ok_or_else(|| invalid("verified seed required"))?;
            cmd.args(["--await-seed", "--grant", &identity.seed_grants.join(",")]);
        } else {
            let seed = self.seed.as_ref().ok_or_else(|| invalid("verified seed required"))?;
            cmd.arg(fs::canonicalize(&seed.binary)?).arg("--grant").arg(identity.seed_grants.join(","));
        }
        // Cover parent death before the host starts monitoring EOF. Mark stray fds
        // CLOEXEC rather than closing std::process's own exec-error pipe early.
        let parent = std::process::id();
        unsafe {
            cmd.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) < 0 { return Err(io::Error::last_os_error()); }
                if libc::getppid() as u32 != parent { return Err(io::Error::from_raw_os_error(libc::EPIPE)); }
                if libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, libc::CLOSE_RANGE_CLOEXEC) < 0
                    || libc::fcntl(fd, libc::F_SETFD, 0) < 0 { return Err(io::Error::last_os_error()); }
                Ok(())
            });
        }
        let child = cmd.spawn()?;
        let gen_dir = self.runtime.join(format!("host-{}.d", child.id()));
        let writer = Writer(child, gen_dir);
        drop(cmd);
        drop(child_fd);
        let mut control = Some(control);
        let mut installed = None;
        let mut negotiated = None;
        if self.wire3 && head.is_none() {
            let mut rpc = Rpc::negotiate(control.take().expect("unused control stream"))?;
            let seed = self.native_seed.as_ref().ok_or_else(|| invalid("verified seed required"))?;
            let refused = |e: RpcError| io::Error::other(format!("{}: {}", e.code, e.message));
            let id = rpc.upload_code(seed.open()?, &seed.artifact)?.map_err(refused)?;
            let root = rpc.install_seed(&id, &identity.seed_hash, &identity.seed_grants)?.map_err(refused)?;
            if root.ir_hash != identity.seed_hash || root.generation == 0 || root.commit_id == 0 {
                return Err(invalid("host installed a different seed"));
            }
            installed = Some(root);
            negotiated = Some(rpc);
        }
        let line = read_response_line(&mut ready).map_err(io::Error::other)?
            .ok_or_else(|| invalid("host exited without ready"))?;
        let ready: Ready = rpc::object(&line)?;
        let r = ready.store;
        if !ready.ready || ready.pid != writer.0.id() || ready.cell_name != identity.cell || r.dir != self.store
            || r.new != head.is_none() || r.restored != head.is_some() || r.reinitialized || r.generation == 0
            || head.as_ref().is_some_and(|h| (h.commit_id, h.generation) != (r.commit_id, r.generation))
            || installed.as_ref().is_some_and(|i| (i.commit_id, i.generation) != (r.commit_id, r.generation))
        { return Err(invalid("unexpected ready/store identity")); }
        let mut rpc = match (negotiated, control) {
            (Some(rpc), _) => rpc,
            (None, Some(control)) if self.wire3 => Rpc::negotiate(control)?,
            (None, Some(control)) => Rpc::new(control)?,
            (None, None) => unreachable!("the control stream is used exactly once"),
        };
        let journal = rpc.confirm_ready(&self.store, identity, (r.commit_id, r.generation))?;
        let (root, live) = self.validate_head(journal)?;
        if head.as_ref().is_some_and(|h| h != live) {
            return Err(invalid("managed head changed during launch"));
        }
        let commits = if self.dispatching { journal.facts().cloned().collect() } else { Vec::new() };
        Ok(Launched {
            running: Running { writer, rpc, since: Instant::now(),
                restored_tick: r.restored.then_some(r.tick), skipped_exec: r.restored.then_some(r.skipped_exec) },
            root,
            commits,
        })
    }
}

fn busy() -> io::Error { io::Error::new(io::ErrorKind::WouldBlock, "managed host unavailable") }
