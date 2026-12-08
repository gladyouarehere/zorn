use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::{fs::OpenOptionsExt, net::UnixStream};
use std::path::Path;
use std::time::{Duration, Instant};

use serde::{Deserialize, Deserializer, de::DeserializeOwned};
use serde_json::{Value, json, value::RawValue};

use crate::managed_ledger::Identity;
use crate::managed_transfer::{Artifact, Call, Client, Kind, MoveError, TransferId, receive_file, send_file};
use crate::managed_wire::{
    CheckpointResult, Fault, Hash, HostStatus, InspectResult, REQUEST_LINE_LIMIT,
    RESPONSE_FRAME_LIMIT, ResumeResult, RpcError, SOURCE_LIMIT, ServiceStatus, SourceResult,
    StateParams, StateResult, WireError, read_line,
};

const CALL_TIMEOUT: Duration = Duration::from_secs(5);
// The v1 numeric ID and v2 string ID have different envelope overheads.
const HOST_FRAME_LIMIT: usize = RESPONSE_FRAME_LIMIT + 32;

pub(super) struct DeadlineStream {
    stream: UnixStream,
    expires: Instant,
}

impl DeadlineStream {
    pub(super) fn new(stream: UnixStream, timeout: Duration) -> io::Result<Self> {
        stream.set_nonblocking(true)?;
        Ok(Self { stream, expires: Instant::now() + timeout })
    }

    fn transfer<T>(&self, events: libc::c_short, mut op: impl FnMut(&UnixStream) -> io::Result<T>) -> io::Result<T> {
        let mut fd = libc::pollfd { fd: self.stream.as_raw_fd(), events, revents: 0 };
        loop {
            let left = self.expires.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            match op(&self.stream) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {},
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                result => return result,
            }
            let ms = left.as_millis().clamp(1, libc::c_int::MAX as u128) as libc::c_int;
            if unsafe { libc::poll(&mut fd, 1, ms) } < 0 {
                let e = io::Error::last_os_error();
                if e.kind() != io::ErrorKind::Interrupted { return Err(e); }
            }
        }
    }
}

impl Read for DeadlineStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.transfer(libc::POLLIN, |mut stream| stream.read(buf))
    }
}

impl Write for DeadlineStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.transfer(libc::POLLOUT, |mut stream| stream.write(buf))
    }

    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}

/// One commit in the exclusive managed host's recovered journal, in journal order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitFact {
    pub commit_id: u64,
    pub parent: Option<u64>,
    pub note: String,
    pub grants: Vec<String>,
    pub candidate_ir_hash: Hash,
    pub generation: u64,
}

/// The private control link: legacy host wire 1 or negotiated private wire 3 (§8.5.1 A87).
enum Link {
    V1(BufReader<DeadlineStream>),
    V3(Client<DeadlineStream>),
}

pub(super) struct Rpc {
    stream: Option<Link>,
    next_id: u64,
    journal: Option<Journal>,
}

/// A pinned read of the active generation's canonical source (`source_open`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceOpened {
    pub transfer_id: TransferId,
    pub artifact: Artifact,
    pub commit_id: u64,
    pub ir_hash: Hash,
    pub granted: Vec<String>,
}

/// `install_seed` result: the durable root of a freshly bootstrapped wire 3 store.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeedInstalled {
    pub commit_id: u64,
    pub generation: u64,
    pub ir_hash: Hash,
}

/// A committed wire 3 `patch`: the §7.3 success fields plus the durable commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchCommitted {
    pub old_gen: u64,
    pub new_gen: u64,
    pub migrated: bool,
    pub probation_ticks: u64,
    pub commit_id: u64,
}

/// A wire 3 checkpoint result, which never names the private file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckpointBrief {
    pub bytes: u64,
    pub tick: u64,
}

/// An anonymous private file for a received object: no path ever names it.
fn anonymous_file() -> io::Result<File> {
    use std::os::fd::FromRawFd;
    // SAFETY: valid NUL-terminated name; the returned descriptor is owned by the File.
    let fd = unsafe { libc::memfd_create(c"zorn-transfer".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn data_error(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

pub(super) fn object<'a, T: Deserialize<'a>>(bytes: &'a [u8]) -> io::Result<T> {
    if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return Err(invalid("expected a JSON object"));
    }
    serde_json::from_slice(bytes).map_err(data_error)
}

fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply<'a> {
    v: u64,
    id: u64,
    ok: bool,
    #[serde(borrow, default, deserialize_with = "present")]
    result: Option<&'a RawValue>,
    #[serde(borrow, default, deserialize_with = "present")]
    error: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct HostInspect {
    cell_name: String,
    status: HostStatus,
    generation: u64,
    ir_hash: Hash,
    state_type_hash: Hash,
    caps: Caps,
    last_fault: Option<Fault>,
    tainted: bool,
    history: History,
}

#[derive(Deserialize)]
struct Caps {
    granted: Vec<String>,
}

#[derive(Deserialize, Default, PartialEq, Eq)]
struct History {
    entries: u64,
    last_seq: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HostSource {
    format: String,
    text: String,
    ir_hash: Hash,
}

impl Rpc {
    pub(super) fn new(stream: UnixStream) -> io::Result<Self> {
        Ok(Self {
            stream: Some(Link::V1(BufReader::new(DeadlineStream::new(stream, CALL_TIMEOUT)?))),
            next_id: 1,
            journal: None,
        })
    }

    /// Offer `[3]` as the first frame. A peer that refuses or does not know `negotiate` is
    /// incompatible (`ErrorKind::Unsupported`); there is no downgrade to wire 1.
    pub(super) fn negotiate(stream: UnixStream) -> io::Result<Self> {
        let client = Client::negotiate(DeadlineStream::new(stream, CALL_TIMEOUT)?, HOST_FRAME_LIMIT)?;
        Ok(Self { stream: Some(Link::V3(client)), next_id: 1, journal: None })
    }

    pub(super) fn wire3(&self) -> bool {
        matches!(self.stream, Some(Link::V3(_)))
    }

    pub(super) fn connected(&self) -> bool {
        match &self.stream {
            Some(Link::V1(_)) => true,
            Some(Link::V3(client)) => client.connected(),
            None => false,
        }
    }

    fn call<T: DeserializeOwned>(&mut self, method: &str, params: Value) -> io::Result<T> {
        self.call_checked(method, params)?
            .map_err(|error| io::Error::other(format!("{}: {}", error.code, error.message)))
    }

    /// Like `call`, but a host error reply stays a structured error. Only a transport or protocol
    /// failure is an `io::Error`, after which the stream is closed.
    pub(super) fn call_checked<T: DeserializeOwned>(
        &mut self,
        method: &str,
        params: Value,
    ) -> io::Result<Result<T, RpcError>> {
        self.call_timed(method, params, CALL_TIMEOUT)
    }

    fn call_timed<T: DeserializeOwned>(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> io::Result<Result<T, RpcError>> {
        let link = self.stream.as_mut().ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotConnected, "the private host stream was lost")
        })?;
        let stream = match link {
            Link::V1(stream) => stream,
            Link::V3(client) => {
                if let Some(stream) = client.get_mut() {
                    stream.expires = Instant::now() + timeout;
                }
                let result = client.call_value(method, params).and_then(|reply| match reply {
                    Ok(value) => serde_json::from_value(value).map(Ok).map_err(data_error),
                    Err(error) => Ok(Err(error)),
                });
                if result.is_err() {
                    self.stream = None;
                }
                return result;
            }
        };
        let id = self.next_id;
        let mut line = json!({"v": 1, "id": id, "method": method, "params": params}).to_string();
        if line.len() > REQUEST_LINE_LIMIT {
            return Ok(Err(RpcError::with_reason(
                "E_BAD_REQUEST", "the request exceeds the private host's line limit", "invalid_line",
            )));
        }
        line.push('\n');
        self.next_id += 1;
        stream.get_mut().expires = Instant::now() + timeout;
        let result = Self::exchange(stream, id, line.as_bytes());
        if result.is_err() {
            self.stream = None;
        }
        result
    }

    fn exchange<T: DeserializeOwned>(
        stream: &mut BufReader<DeadlineStream>,
        id: u64,
        line: &[u8],
    ) -> io::Result<Result<T, RpcError>> {
        stream.get_mut().write_all(line)?;
        let bytes = read_line(stream, HOST_FRAME_LIMIT - 1)
            .map_err(|error| match error {
                WireError::Io(error) => error,
                _ => data_error(error),
            })?
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "the host closed its stream"))?;
        if !stream.buffer().is_empty() {
            return Err(invalid("unsolicited data on the private host stream"));
        }
        let reply: Reply<'_> = object(&bytes)?;
        if reply.v != 1 || reply.id != id {
            return Err(invalid("private host reply does not match the request"));
        }
        match (reply.ok, reply.result, reply.error) {
            (true, Some(result), None) => object(result.get().as_bytes()).map(Ok),
            (false, None, Some(error)) => object(error.get().as_bytes()).map(Err),
            _ => Err(invalid("invalid private host reply envelope")),
        }
    }

    pub(super) fn tainted(&mut self) -> io::Result<bool> {
        #[derive(Deserialize)]
        struct Taint {
            tainted: bool,
        }
        self.call::<Taint>("inspect", json!({"brief": true}))
            .map(|report| report.tainted)
    }

    fn verified(
        &mut self,
        cell: &str,
        store: &Path,
        identity: &Identity,
    ) -> io::Result<(HostInspect, &Journal)> {
        let mut host: HostInspect = self.call("inspect", json!({"brief": true}))?;
        // Only the private writer can publish a commit. Ordinary reads should not
        // replay the entire journal or reopen artifact manifests on every request.
        if self.journal.as_ref().is_none_or(|j| j.history != host.history) {
            let checked = read_journal(store, false).and_then(|j| {
                j.validate(cell, store, identity)?;
                Ok(j)
            });
            self.journal = Some(checked.inspect_err(|_| self.stream = None)?);
        }
        let journal = self.journal.as_ref().expect("loaded above");
        let head = journal.head()?;
        host.caps.granted.sort_unstable();
        if host.cell_name != cell
            || host.generation != head.fact.generation
            || host.ir_hash != head.fact.candidate_ir_hash
            || host.state_type_hash != head.state_type_hash
            || host.caps.granted != head.fact.grants
            || host.history != journal.history
        {
            self.stream = None;
            return Err(invalid("private host inspection disagrees with the journal"));
        }
        Ok((host, journal))
    }

    pub(super) fn confirm_ready(
        &mut self,
        store: &Path,
        identity: &Identity,
        expected: (u64, u64),
    ) -> io::Result<&Journal> {
        let cell = &identity.cell;
        let (host, journal) = self.verified(cell, store, identity)?;
        let head = &journal.head()?.fact;
        if host.tainted || (head.commit_id, head.generation) != expected {
            return Err(invalid("unhealthy or inconsistent host"));
        }
        Ok(journal)
    }

    pub(super) fn inspect(
        &mut self,
        cell: &str,
        store: &Path,
        identity: &Identity,
    ) -> io::Result<(InspectResult, bool)> {
        let (host, journal) = self.verified(cell, store, identity)?;
        Ok((
            InspectResult {
                cell: host.cell_name,
                status: ServiceStatus::Ready,
                host_status: Some(host.status),
                last_fault: host.last_fault,
                restored_tick: None,
                skipped_exec: None,
                commit_id: journal.commits.last().map(|commit| commit.fact.commit_id),
                ir_hash: Some(host.ir_hash),
                state_type_hash: Some(host.state_type_hash),
                granted: Some(host.caps.granted),
            },
            host.tainted,
        ))
    }

    pub(super) fn source(
        &mut self,
        cell: &str,
        store: &Path,
        identity: &Identity,
    ) -> io::Result<SourceResult> {
        let (host, journal) = self.verified(cell, store, identity)?;
        if host.tainted {
            return Err(invalid("the private host is tainted"));
        }
        // Only this stream can advance the generation; the supervisor serializes its calls.
        let commit_id = journal.head()?.fact.commit_id;
        if self.wire3() {
            return self.source_inline(commit_id, &host.ir_hash);
        }
        let source: HostSource = self.call("source", json!({"format": "zorn"}))?;
        if source.format != "zorn" || source.ir_hash != host.ir_hash || source.text.len() > SOURCE_LIMIT {
            self.stream = None;
            return Err(invalid("private host source has an invalid format, hash or size"));
        }
        Ok(SourceResult {
            text: source.text,
            ir_hash: source.ir_hash,
            commit_id,
        })
    }

    /// The published head as one verified sample: durable `commit_id`, `generation` and
    /// `ir_hash` from a host inspection that agrees with its journal (§8.8.3).
    pub(super) fn published(&mut self, cell: &str, store: &Path, identity: &Identity) -> io::Result<(u64, u64, Hash)> {
        let (host, journal) = self.verified(cell, store, identity)?;
        if host.tainted {
            return Err(invalid("the private host is tainted"));
        }
        let head = &journal.head()?.fact;
        Ok((head.commit_id, head.generation, host.ir_hash))
    }

    /// The canonical IR of the active generation, whose bytes must hash to `ir_hash`. Only the
    /// host wire 1 `source` form reads IR; private wire 3 lists no IR read (`Unsupported`).
    pub(super) fn source_ir(&mut self, ir_hash: &Hash) -> io::Result<Vec<u8>> {
        if self.wire3() {
            return Err(io::Error::new(io::ErrorKind::Unsupported, "private wire 3 has no IR read"));
        }
        let source: HostSource = self.call("source", json!({"format": "ir"}))?;
        let digest = crate::managed_transfer::Artifact::of(source.text.as_bytes()).sha256;
        if source.format != "ir" || source.ir_hash != *ir_hash || digest != *ir_hash {
            self.stream = None;
            return Err(invalid("private host IR has an invalid format or hash"));
        }
        Ok(source.text.into_bytes())
    }

    pub(super) fn checkpoint(&mut self) -> io::Result<Result<CheckpointResult, RpcError>> {
        if self.wire3() {
            // Wire 3 never discloses the host-private checkpoint path (§8.5.1).
            return Ok(Err(RpcError::with_reason(
                "E_UNKNOWN_METHOD", "the private wire 3 checkpoint has no file path", "wire3_checkpoint",
            )));
        }
        self.call_checked("checkpoint", json!({}))
    }

    /// `checkpoint {}` on either link, without the private path.
    pub(super) fn checkpoint_brief(&mut self) -> io::Result<Result<CheckpointBrief, RpcError>> {
        if self.wire3() {
            return self.call_checked("checkpoint", json!({}));
        }
        Ok(self.call_checked::<CheckpointResult>("checkpoint", json!({}))?
            .map(|c| CheckpointBrief { bytes: c.bytes, tick: c.tick }))
    }

    fn require_wire3(&self) -> io::Result<()> {
        if self.wire3() { Ok(()) } else { Err(io::Error::new(io::ErrorKind::Unsupported, "requires private wire 3")) }
    }

    /// Map a whole-object move: a peer refusal stays structured; a transport failure or bytes
    /// that contradict their descriptor make the link untrustworthy.
    fn moved(&mut self, result: Result<(), MoveError>) -> io::Result<Result<(), RpcError>> {
        match result {
            Ok(()) => Ok(Ok(())),
            Err(MoveError::Refused(e)) => Ok(Err(e)),
            Err(MoveError::Io(e)) => {
                self.stream = None;
                Err(e)
            }
            Err(MoveError::Invalid(e)) => {
                self.stream = None;
                Err(data_error(e))
            }
        }
    }

    /// Release a transfer; idempotent on the host. Failure closes the link.
    pub(super) fn transfer_close(&mut self, transfer_id: &TransferId) -> io::Result<()> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Closed {}
        match self.call_checked::<Closed>("transfer_close", json!({"transfer_id": transfer_id}))? {
            Ok(Closed {}) => Ok(()),
            Err(e) => {
                self.stream = None;
                Err(io::Error::other(format!("{}: {}", e.code, e.message)))
            }
        }
    }

    /// Pin the active generation's canonical source; the caller must close the handle.
    pub(super) fn source_open(&mut self) -> io::Result<Result<SourceOpened, RpcError>> {
        self.require_wire3()?;
        let mut opened: Result<SourceOpened, RpcError> = self.call_checked("source_open", json!({}))?;
        if let Ok(o) = &mut opened {
            o.granted.sort_unstable();
        }
        Ok(opened)
    }

    /// Pin IR only when its descriptor and generation agree with the sampled durable head.
    pub(super) fn source_open_ir(&mut self, commit_id: u64, ir_hash: &Hash) -> io::Result<Result<SourceOpened, RpcError>> {
        self.require_wire3()?;
        let opened: Result<SourceOpened, RpcError> = self.call_checked("source_open", json!({"format": "ir"}))?;
        match opened {
            Ok(mut opened) if opened.commit_id == commit_id && opened.ir_hash == *ir_hash
                && opened.artifact.sha256 == *ir_hash => {
                opened.granted.sort_unstable();
                Ok(Ok(opened))
            }
            Err(e) if e.code == "E_TRANSFER_LIMIT" => Ok(Err(e)),
            _ => {
                self.stream = None;
                Err(invalid("private host IR pin disagrees with the published base"))
            }
        }
    }

    pub(super) fn receive_ir(&mut self, transfer_id: &TransferId, artifact: &Artifact, dest: &File)
        -> io::Result<Result<(), RpcError>>
    {
        match self.receive(transfer_id, artifact, Kind::Text, dest)? {
            Err(e) if e.code != "E_TRANSFER_LIMIT" => {
                self.stream = None;
                Err(invalid("private host refused its pinned IR transfer"))
            }
            result => Ok(result),
        }
    }

    /// Download a pinned object into `dest`, validating chunks and then the whole object.
    pub(super) fn receive(&mut self, transfer_id: &TransferId, artifact: &Artifact, kind: Kind, dest: &File)
        -> io::Result<Result<(), RpcError>>
    {
        self.require_wire3()?;
        let result = receive_file(self, transfer_id, artifact, kind, dest);
        self.moved(result)
    }

    /// Wire 2 inline source through the wire 3 backend: at most `SOURCE_LIMIT` bytes, from the
    /// same published generation the caller sampled.
    fn source_inline(&mut self, commit_id: u64, ir_hash: &Hash) -> io::Result<SourceResult> {
        let opened = self.source_open()?.map_err(|e| io::Error::other(format!("{}: {}", e.code, e.message)))?;
        let id = opened.transfer_id.clone();
        if opened.commit_id != commit_id || opened.ir_hash != *ir_hash {
            self.stream = None;
            return Err(invalid("private host source pin disagrees with the journal"));
        }
        if opened.artifact.length > SOURCE_LIMIT as u64 {
            self.transfer_close(&id)?;
            return Err(io::Error::new(io::ErrorKind::FileTooLarge, "canonical source exceeds the inline limit"));
        }
        let file = anonymous_file()?;
        let received = self.receive(&id, &opened.artifact, Kind::Text, &file)?;
        self.transfer_close(&id)?;
        received.map_err(|e| io::Error::other(format!("{}: {}", e.code, e.message)))?;
        let mut text = String::new();
        (&file).take(opened.artifact.length).read_to_string(&mut text)?;
        Ok(SourceResult { text, ir_hash: opened.ir_hash, commit_id })
    }

    /// `code_open` plus a bounded upload and seal of one validated native object.
    pub(super) fn upload_code(&mut self, file: &File, artifact: &Artifact) -> io::Result<Result<TransferId, RpcError>> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Opened {
            transfer_id: TransferId,
        }
        self.require_wire3()?;
        let opened = match self.call_checked::<Opened>("code_open", json!({"artifact": artifact}))? {
            Ok(opened) => opened,
            Err(e) => return Ok(Err(e)),
        };
        let sent = send_file(self, &opened.transfer_id, file, artifact);
        match self.moved(sent)? {
            Ok(()) => Ok(Ok(opened.transfer_id)),
            Err(e) => {
                self.transfer_close(&opened.transfer_id)?;
                Ok(Err(e))
            }
        }
    }

    /// Bootstrap the empty marked store from a sealed code upload (`--await-seed` only).
    pub(super) fn install_seed(&mut self, transfer_id: &TransferId, ir_hash: &Hash, granted: &[String])
        -> io::Result<Result<SeedInstalled, RpcError>>
    {
        self.require_wire3()?;
        // Creating the cell loads and initializes it; allow the launch deadline, not one call's.
        self.call_timed("install_seed", json!({"transfer_id": transfer_id, "ir_hash": ir_hash, "granted": granted}),
            Duration::from_secs(60))
    }

    /// Wire 3 `patch` of a sealed code upload with the exact base and approved delta.
    pub(super) fn patch_wire3(&mut self, transfer_id: &TransferId, proposal_id: &Hash, base_commit: u64,
        base_ir_hash: &Hash, ir_hash: &Hash, added_caps: &[String]) -> io::Result<Result<PatchCommitted, RpcError>>
    {
        self.require_wire3()?;
        #[cfg(feature = "bench-managed")]
        if let Some(target) = std::env::var_os("ZORN_BENCH_PATCH_TICK") {
            let target: u64 = target.to_string_lossy().parse().map_err(data_error)?;
            let start = Instant::now();
            loop {
                let inspect: Value = self.call("inspect", json!({"brief": true}))?;
                let tick = inspect["tick"].as_u64().ok_or_else(|| invalid("missing benchmark tick"))?;
                let tick_ms = inspect["timing"]["tick_ms"].as_u64()
                    .ok_or_else(|| invalid("missing benchmark tick interval"))?;
                if inspect["status"] != "running" || tick > target {
                    return Err(invalid("running host missed the benchmark patch tick"));
                }
                if tick == target { break; }
                let delay = (target - tick).saturating_mul(tick_ms).saturating_sub(30).clamp(1, 1000);
                std::thread::sleep(Duration::from_millis(delay));
            }
            eprintln!("bench sync_ns {}", start.elapsed().as_nanos());
        }
        self.call_checked("patch", json!({"transfer_id": transfer_id, "proposal_id": proposal_id,
            "base_commit": base_commit, "base_ir_hash": base_ir_hash, "ir_hash": ir_hash, "added_caps": added_caps}))
    }

    /// §8.2 `state` with only the parameters the caller set; the host applies its defaults.
    pub(super) fn state(&mut self, params: &StateParams) -> io::Result<Result<StateResult, RpcError>> {
        // The native v1 path resolver takes a C string; do not silently project
        // the prefix of a different path requested on the managed channel.
        if params.path.as_ref().is_some_and(|path| path.contains('\0')) {
            return Ok(Err(RpcError::with_reason(
                "E_PATH_INVALID", "the state path contains a NUL character", "invalid_path",
            )));
        }
        self.call_checked("state", serde_json::to_value(params).map_err(data_error)?)
    }

    pub(super) fn resume(&mut self) -> io::Result<Result<ResumeResult, RpcError>> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Resumed {
            status: HostStatus,
            #[serde(rename = "tick")]
            _tick: u64,
        }
        Ok(self.call_checked::<Resumed>("resume", json!({}))?.map(|r| ResumeResult { status: r.status }))
    }

    /// §7.3 `patch` with the managed fixed policy: full snapshot, one probation tick, the
    /// normal 200 ms deadline and only the proposal's approved grant extension.
    pub(super) fn patch(
        &mut self,
        so_path: &Path,
        ir_hash: &Hash,
        base_ir_hash: &Hash,
        note: &str,
        added_caps: &[String],
    ) -> io::Result<Result<PatchOutcome, RpcError>> {
        // Wire 3 has no path-based patch; nothing is sent.
        self.require_wire3().err().ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, "path patch on wire 3"))?;
        self.call_checked(
            "patch",
            json!({"so_path": so_path, "ir_hash": ir_hash, "base_ir_hash": base_ir_hash,
                "probation_ticks": 1, "deadline_ms": 200, "snapshot": "full", "grant": added_caps, "note": note}),
        )
    }

    pub(super) fn commits(
        &mut self,
        cell: &str,
        store: &Path,
        identity: &Identity,
    ) -> io::Result<Vec<CommitFact>> {
        self.journal = None; // reconciliation requires fresh, complete evidence
        let (host, journal) = self.verified(cell, store, identity)?;
        if host.tainted {
            return Err(invalid("cannot reconcile with a tainted host"));
        }
        Ok(journal.commits.iter().map(|commit| commit.fact.clone()).collect())
    }
}

impl Call for Rpc {
    fn call_value(&mut self, method: &str, params: Value) -> io::Result<Result<Value, RpcError>> {
        self.call_checked(method, params)
    }
}

/// The host's reply to a committed `patch` (§8.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchOutcome {
    pub old_gen: u64,
    pub new_gen: u64,
    pub migrated: bool,
    pub probation_ticks: u64,
}

// A v0.1 journal record including LF cannot exceed ZORN_JSON_MAX_INPUT.
pub(super) const JOURNAL_LINE_LIMIT: u64 = 1 << 20;
const MANIFEST_LIMIT: u64 = 64 << 20;

#[derive(Deserialize)]
struct Record {
    seq: u64,
    #[serde(rename = "time")]
    _time: i64,
    #[serde(flatten)]
    body: RecordBody,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum RecordBody {
    Reserve { #[serde(rename = "gen")] generation: u64 },
    Commit(CommitRecord),
    Checkpoint { commit: u64, #[serde(rename = "gen")] generation: u64 },
    Attempt {
        #[serde(rename = "gen", deserialize_with = "Option::deserialize")]
        generation: Option<u64>,
    },
    Exec { #[serde(rename = "gen")] generation: u64 },
    Fault { #[serde(rename = "gen")] generation: u64 },
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Transition {
    Start,
    Patch,
}

#[derive(Deserialize)]
struct CommitRecord {
    #[serde(rename = "gen")]
    generation: u64,
    transition: Transition,
    #[serde(deserialize_with = "Option::deserialize")]
    parent: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    target: Option<u64>,
    artifact: Hash,
    ir_hash: Hash,
    #[serde(deserialize_with = "Option::deserialize")]
    base_ir_hash: Option<Hash>,
    state_type_hash: Hash,
    #[serde(deserialize_with = "Option::deserialize")]
    checkpoint: Option<CommitCheckpoint>,
    probation_ticks: u64,
    grants: Vec<String>,
    note: String,
}

#[derive(Deserialize)]
struct CommitCheckpoint {
    #[serde(rename = "bytes")]
    _bytes: u64,
}

struct Commit {
    fact: CommitFact,
    artifact: Hash,
    state_type_hash: Hash,
}

#[derive(Default)]
pub(super) struct Journal {
    commits: Vec<Commit>,
    history: History,
}

impl Journal {
    pub(super) fn facts(&self) -> impl DoubleEndedIterator<Item = &CommitFact> + Clone {
        self.commits.iter().map(|commit| &commit.fact)
    }

    fn head(&self) -> io::Result<&Commit> {
        self.commits.last().ok_or_else(|| invalid("the recovered journal has no root"))
    }

    fn validate(&self, cell: &str, store: &Path, identity: &Identity) -> io::Result<&Commit> {
        let head = self.head()?;
        let root = &self.commits[0];
        if cell != identity.cell
            || root.fact.candidate_ir_hash != identity.seed_hash
            || root.fact.grants != identity.seed_grants
        {
            return Err(invalid("the journal root does not match the bootstrap identity"));
        }
        check_manifest(store, cell, root)?;
        if head.artifact != root.artifact {
            check_manifest(store, cell, head)?;
        } else if head.fact.candidate_ir_hash != root.fact.candidate_ir_hash
            || head.state_type_hash != root.state_type_hash
        {
            return Err(invalid("the journal assigns different identities to one artifact"));
        }
        Ok(head)
    }
}

fn regular_file(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(invalid("expected a regular host store file"));
    }
    Ok(file)
}

fn check_manifest(store: &Path, cell: &str, commit: &Commit) -> io::Result<()> {
    #[derive(Deserialize)]
    struct Manifest {
        cell_name: String,
        ir_hash: Hash,
        state_type_hash: Hash,
    }
    let path = store.join("artifacts").join(commit.artifact.as_str()).join("manifest.json");
    let file = regular_file(&path)?;
    if file.metadata()?.len() > MANIFEST_LIMIT {
        return Err(invalid("host artifact manifest is too large"));
    }
    let mut reader = BufReader::new(file.take(MANIFEST_LIMIT + 1));
    let manifest: Manifest = serde_json::from_reader(&mut reader).map_err(data_error)?;
    if reader.get_ref().limit() == 0 {
        return Err(invalid("host artifact manifest is too large"));
    }
    if manifest.cell_name != cell
        || manifest.ir_hash != commit.fact.candidate_ir_hash
        || manifest.state_type_hash != commit.state_type_hash
    {
        return Err(invalid("host artifact manifest does not match its journal commit"));
    }
    Ok(())
}

fn read_journal(store: &Path, preflight: bool) -> io::Result<Journal> {
    let file = match regular_file(&store.join("journal.ndjson")) {
        Ok(file) => file,
        Err(error) if preflight && error.kind() == io::ErrorKind::NotFound => {
            return Ok(Journal::default());
        }
        Err(error) => return Err(error),
    };
    let len = file.metadata()?.len();
    let mut reader = BufReader::new(file.take(len));
    let journal = scan(&mut reader, preflight)?;
    if reader.get_ref().limit() != 0 {
        return Err(invalid("short read of the host journal"));
    }
    Ok(journal)
}

fn scan(reader: &mut impl BufRead, preflight: bool) -> io::Result<Journal> {
    let mut journal = Journal::default();
    let mut line = Vec::new();
    let mut seq = 0u64;
    let mut max_gen = 0;
    let mut pending = false;
    loop {
        line.clear();
        let n = (&mut *reader).take(JOURNAL_LINE_LIMIT).read_until(b'\n', &mut line)?;
        if n == 0 {
            return Ok(journal);
        }
        if line.pop() != Some(b'\n') {
            // Launch may ask the host to repair a torn tail; reconciliation may not ignore one.
            if preflight {
                if (n as u64) < JOURNAL_LINE_LIMIT { return Ok(journal); }
                // A long unterminated tail is still a torn write, but a long
                // complete record is corrupt. Check for LF without buffering it.
                loop {
                    let chunk = reader.fill_buf()?;
                    if chunk.is_empty() { return Ok(journal); }
                    if chunk.contains(&b'\n') { break; }
                    let size = chunk.len();
                    reader.consume(size);
                }
            }
            return Err(invalid("incomplete or oversized host journal record"));
        }
        let row: Record = object(&line)?;
        if seq >= row.seq {
            return Err(invalid("host journal sequence does not increase"));
        }
        seq = row.seq;
        let head = journal.commits.last();
        match row.body {
            RecordBody::Reserve { generation } if generation > max_gen => {
                max_gen = generation;
                pending = true;
                continue;
            }
            RecordBody::Commit(row) if pending && row.generation == max_gen => {
                journal.commits.push(commit_fact(seq, row, head)?);
                pending = false;
            }
            RecordBody::Checkpoint { commit, generation }
                if head.is_some_and(|h| h.fact.commit_id == commit && h.fact.generation == generation) =>
            {
                continue;
            }
            RecordBody::Attempt { generation } if head.is_some() => {
                if let Some(generation) = generation {
                    if !pending || generation != max_gen {
                        return Err(invalid("host journal attempt has no matching reservation"));
                    }
                    pending = false;
                }
            }
            RecordBody::Exec { generation } if head.is_some_and(|h| h.fact.generation == generation) => (),
            RecordBody::Fault { generation } if head.is_some_and(|h| h.fact.generation == generation) => continue,
            _ => return Err(invalid("host journal record is inconsistent with its prefix")),
        }
        journal.history.entries += 1;
        journal.history.last_seq = seq;
    }
}

fn commit_fact(seq: u64, mut row: CommitRecord, head: Option<&Commit>) -> io::Result<Commit> {
    row.grants.sort_unstable();
    if row.grants.iter().any(|grant| grant.is_empty() || grant.contains('\0'))
        || row.grants.windows(2).any(|p| p[0] == p[1])
        || row.note.contains('\0')
        || row.target.is_some()
    {
        return Err(invalid("invalid managed journal commit"));
    }
    let valid = match head {
        None => row.transition == Transition::Start
            && row.parent.is_none()
            && row.probation_ticks == 0
            && row.base_ir_hash.is_none()
            && row.checkpoint.is_some()
            && row.note.is_empty(),
        Some(head) => row.transition == Transition::Patch
            && row.probation_ticks == 1
            && row.checkpoint.is_some()
            && row.parent == Some(head.fact.commit_id)
            && row.base_ir_hash.as_ref() == Some(&head.fact.candidate_ir_hash)
            && head.fact.grants.iter().all(|grant| row.grants.binary_search(grant).is_ok())
            && row.note.strip_prefix("managed:").is_some_and(|id| id.parse::<Hash>().is_ok()),
    };
    if !valid {
        return Err(invalid("invalid managed journal commit lineage"));
    }
    Ok(Commit {
        fact: CommitFact {
            commit_id: seq,
            parent: row.parent,
            note: row.note,
            grants: row.grants,
            candidate_ir_hash: row.ir_hash,
            generation: row.generation,
        },
        artifact: row.artifact,
        state_type_hash: row.state_type_hash,
    })
}

/// Read-only launch preflight. The host still acquires the store lock and recovers the journal.
pub(super) fn preflight(store: &Path, identity: &Identity) -> io::Result<Option<Journal>> {
    let journal = read_journal(store, true)?;
    if journal.commits.is_empty() {
        return Ok(None);
    }
    journal.validate(&identity.cell, store, identity)?;
    Ok(Some(journal))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_launch_preflight_may_ignore_a_torn_record() {
        let journal = b"{\"seq\":1,\"time\":0,\"type\":\"reserve\",\"gen\":1}\n{\"seq\":2,\"type\":\"commit\"";
        assert!(scan(&mut &journal[..], true).unwrap().commits.is_empty());
        assert!(scan(&mut &journal[..], false).is_err());
        let mut tail = vec![b' '; JOURNAL_LINE_LIMIT as usize + 1];
        assert!(scan(&mut &tail[..], true).unwrap().commits.is_empty());
        tail.push(b'\n');
        assert!(scan(&mut &tail[..], true).is_err());
    }

    #[test]
    fn mismatched_reply_closes_the_connection_before_another_request() {
        let (client, mut host) = UnixStream::pair().unwrap();
        host.write_all(b"{\"v\":1,\"id\":2,\"ok\":true,\"result\":{\"tainted\":false}}\n")
            .unwrap();
        let mut rpc = Rpc::new(client).unwrap();
        assert_eq!(rpc.tainted().unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert_eq!(rpc.checkpoint().unwrap_err().kind(), io::ErrorKind::NotConnected);
    }

    #[test]
    fn available_data_does_not_extend_the_exchange_deadline() {
        let (client, mut host) = UnixStream::pair().unwrap();
        host.write_all(b"partial frame").unwrap();
        let mut stream = DeadlineStream::new(client, Duration::ZERO).unwrap();
        assert_eq!(stream.read(&mut [0]).unwrap_err().kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn invalid_private_requests_never_reach_the_host() {
        let (client, mut host) = UnixStream::pair().unwrap();
        let mut rpc = Rpc::new(client).unwrap();
        let params = StateParams { path: Some("x".repeat(REQUEST_LINE_LIMIT)), ..Default::default() };
        assert_eq!(rpc.state(&params).unwrap().unwrap_err().details["reason"], "invalid_line");
        let nul = StateParams { path: Some("count\0.invalid".into()), ..Default::default() };
        assert_eq!(rpc.state(&nul).unwrap().unwrap_err().code, "E_PATH_INVALID");

        host.write_all(b"{\"v\":1,\"id\":1,\"ok\":true,\"result\":{\"tainted\":false}}\n")
            .unwrap();
        assert!(!rpc.tainted().unwrap(), "a rejected request closed or advanced the host stream");
    }

    #[test]
    fn ir_descriptor_disagreement_disconnects_private_host() {
        let (client, host) = UnixStream::pair().unwrap();
        let peer = std::thread::spawn(move || {
            let mut host = BufReader::new(host);
            let mut request = String::new();
            host.read_line(&mut request).unwrap();
            writeln!(host.get_mut(), "{{\"v\":2,\"id\":\"n\",\"ok\":true,\"result\":{{\"version\":3}}}}").unwrap();
            request.clear();
            host.read_line(&mut request).unwrap();
            let request: Value = serde_json::from_str(&request).unwrap();
            assert_eq!(request["params"], json!({"format": "ir"}));
            let reply = json!({"v": 3, "id": "r1", "ok": true, "result": {
                "transfer_id": "1".repeat(32), "artifact": {"length": 1, "sha256": "b".repeat(64)},
                "commit_id": 7, "ir_hash": "a".repeat(64), "granted": []
            }});
            writeln!(host.get_mut(), "{reply}").unwrap();
        });
        let mut rpc = Rpc::negotiate(client).unwrap();
        let sample: Hash = "a".repeat(64).parse().unwrap();
        assert_eq!(rpc.source_open_ir(7, &sample).unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert!(!rpc.connected());
        peer.join().unwrap();
    }
}
