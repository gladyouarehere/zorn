//! Single-writer managed control journal (§8.5.1). Never writes the host's `cell/`.
use crate::managed_transfer::{Artifact, Kind, validate_file};
use crate::managed_wire::{
    Approval, Decision, Hash, Nonce, Receipt, ReviewResult, RpcError, SOURCE_LIMIT, SubmitParams,
    VerifyResult, proposal_id,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub cell: String,
    pub seed_hash: Hash,
    pub seed_grants: Vec<String>,
    /// Wire 3 only: the exact seed bytes. Both present or both absent; absent fields are
    /// omitted so a legacy bootstrap row re-encodes byte for byte.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed_source_length: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed_source_hash: Option<Hash>,
}

impl Identity {
    fn valid(&self) -> bool {
        !self.cell.is_empty()
            && sorted(&self.seed_grants)
            && self.seed_source_length.is_some() == self.seed_source_hash.is_some()
    }
    fn wire3(&self) -> bool {
        self.seed_source_hash.is_some()
    }
    fn seed_artifact(&self) -> Option<Artifact> {
        Some(Artifact { length: self.seed_source_length?, sha256: self.seed_source_hash.clone()? })
    }
}

/// The only transfer contract version this ledger records (§8.5.1, wire 3 durability).
const TRANSFER_CONTRACT: u32 = 3;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    proposal_id: Hash,
    source_hash: Hash,
    /// Present exactly for intents recorded after the transfer contract marker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_length: Option<u64>,
    nonce: Nonce,
    base_commit: u64,
    base_ir_hash: Hash,
    checked: VerifyResult,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Event {
    TransferContract { version: u32 },
    OperatorBootstrap { identity: Identity },
    SupervisorRoot { commit_id: u64 },
    SupervisorFirstBackoff,
    AgentSubmit { intent: Intent },
    OperatorApprove { id: Hash },
    OperatorDeny { id: Hash },
    OperatorRecheckFailed { id: Hash, error: RpcError },
    SupervisorFinish { receipt: Receipt },
    Restart { event: RestartEvent },
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestartEvent {
    Attempt,
    Latch,
    HealthyReset,
    OperatorReset,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RestartBudget {
    pub attempts: u8,
    pub crash_loop: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Boundary {
    BeforeObjectRename,
    BeforeAppend,
    BeforeSync,
    AfterSync,
}

/// Only a freshly recorded Dispatching transition permits sending to the host.
#[derive(Debug, PartialEq, Eq)]
pub enum Publication {
    Recorded(Receipt),
    Existing(Receipt),
}

struct Entry {
    intent: Intent,
    decision: Decision,
    receipt: Receipt,
}

pub struct Ledger {
    root_lock: File,
    objects: File,
    journal: File,
    identity: Identity,
    root_commit: Option<u64>,
    contract_seq: Option<u64>, // sequence of the transfer contract marker row
    latest_committed: Option<(u64, u64, Hash)>, // commit, generation, proposal ID
    first_backoff: bool,
    seq: u64,
    entries: BTreeMap<Hash, Entry>,
    index_budget: u64,
    index_charge: u64,
    pending: Option<Hash>,
    dispatching: Option<Hash>,
    budget: RestartBudget,
    uncertain: AtomicBool,
    hook: fn(Boundary) -> io::Result<()>,
}

fn invalid(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}
fn busy() -> io::Error {
    io::Error::new(io::ErrorKind::WouldBlock, "proposal slot occupied")
}
fn unknown() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "unknown_proposal")
}
fn required_file(e: io::Error) -> io::Error {
    if e.kind() == io::ErrorKind::NotFound { invalid("incomplete managed store") } else { e }
}
fn digest(bytes: &[u8]) -> Hash {
    format!("{:x}", Sha256::digest(bytes))
        .parse()
        .expect("SHA-256 hex")
}
fn sorted(values: &[String]) -> bool {
    values.iter().all(|v| !v.is_empty()) && values.windows(2).all(|p| p[0] < p[1])
}

fn definitive(error: &RpcError) -> bool {
    error.code != "E_TRANSPORT"
        && error.details.get("indeterminate") != Some(&serde_json::Value::Bool(true))
}

// Linux managed deployment: anchor every child open to an already opened directory.
fn anchor(dir: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()))
}
fn directory(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)
}
fn private(file: File, dir: bool) -> io::Result<File> {
    let m = file.metadata()?;
    if m.uid() != unsafe { libc::geteuid() }
        || m.mode() & 0o7777 != if dir { 0o700 } else { 0o600 }
        || !(if dir {
            m.is_dir()
        } else {
            m.is_file() && m.nlink() == 1
        })
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "expected operator-private store entry",
        ));
    }
    Ok(file)
}
fn root_lock(path: &Path) -> io::Result<File> {
    let mut dir = directory(Path::new(if path.is_absolute() { "/" } else { "." }))?;
    for component in path.components() {
        match component {
            Component::Normal(name) => {
                let child = directory(&anchor(&dir).join(name))?;
                dir = child;
            }
            Component::RootDir | Component::CurDir => (),
            _ => return Err(invalid("store path must not traverse parents")),
        }
    }
    let dir = private(dir, true)?;
    dir.try_lock().map_err(io::Error::from)?;
    directory(&anchor(&dir).join(".."))?.sync_all()?;
    Ok(dir)
}
fn mkdir(path: &Path) -> io::Result<()> {
    DirBuilder::new().mode(0o700).create(path)
}
fn data_file(path: &Path, write: bool, create: bool) -> io::Result<File> {
    private(
        OpenOptions::new()
            .read(true)
            .write(write)
            .create_new(create)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?,
        false,
    )
}

fn remove_staging(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        r => r,
    }
}

fn corrupt_source(e: io::Error) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e)
}

fn open_source(objects: &File, hash: &Hash, length: Option<u64>) -> io::Result<(File, Artifact)> {
    let file = data_file(&anchor(objects).join(hash.as_str()), false, false)?;
    let size = file.metadata()?.len();
    if length.map_or(size > SOURCE_LIMIT as u64, |n| size != n) {
        return Err(invalid("invalid source object length"));
    }
    let artifact = Artifact { length: size, sha256: hash.clone() };
    validate_file(&file, &artifact, Kind::Text).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok((file, artifact))
}

/// Sync the exact immutable object before publishing any row that references it.
fn publish_object(objects: &File, mut source: impl Read, artifact: &Artifact,
    before_rename: impl FnOnce() -> io::Result<()>) -> io::Result<bool>
{
    let dir = anchor(objects);
    match open_source(objects, &artifact.sha256, Some(artifact.length)) {
        Ok((mut existing, _)) => {
            let mut left = artifact.length;
            let (mut original, mut incoming) = ([0; 8192], [0; 8192]);
            while left != 0 {
                let n = left.min(original.len() as u64) as usize;
                existing.read_exact(&mut original[..n])?;
                source.read_exact(&mut incoming[..n])?;
                if original[..n] != incoming[..n] {
                    return Err(invalid("conflicting source object"));
                }
                left -= n as u64;
            }
            if source.read(&mut incoming[..1])? != 0 {
                return Err(invalid("conflicting source object length"));
            }
            objects.sync_all()?;
            return Ok(false);
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    let tmp = dir.join(".writing");
    remove_staging(&tmp)?;
    let result = (|| {
        let mut file = data_file(&tmp, true, true)?;
        io::copy(&mut source.take(artifact.length.saturating_add(1)), &mut file)?;
        validate_file(&file, artifact, Kind::Text).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        file.sync_all()?;
        before_rename()?;
        fs::rename(&tmp, dir.join(artifact.sha256.as_str()))?;
        objects.sync_all()
    })();
    if result.is_err() {
        let _ = remove_staging(&tmp);
    }
    result.map(|()| true)
}

// Leave space for the journal envelope around the largest public terminal error.
const ROW_LIMIT: usize = crate::managed_wire::RESPONSE_FRAME_LIMIT + 4096;

// Charge retained rows by encoded metadata plus a fixed per-entry overhead. Decoded strings,
// JSON nodes and B-tree entries use bounded space per byte of this projection.
const INDEX_ENTRY_OVERHEAD: u64 = 512;
const DEFAULT_INDEX_BUDGET: u64 = 128 << 20;

fn index_budget() -> io::Result<u64> {
    match std::env::var("AGENTLANG_MANAGED_INDEX_MEMORY") {
        Err(std::env::VarError::NotPresent) => Ok(DEFAULT_INDEX_BUDGET),
        value => value.ok().and_then(|v| v.parse().ok()).filter(|n| *n != 0)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput,
                "AGENTLANG_MANAGED_INDEX_MEMORY must be a positive integer")),
    }
}

fn index_delta(event: &Event, bytes: usize) -> u64 {
    match event {
        Event::AgentSubmit { .. } | Event::OperatorRecheckFailed { .. } | Event::SupervisorFinish { .. } =>
            bytes as u64 + INDEX_ENTRY_OVERHEAD,
        _ => 0,
    }
}

fn read_row(reader: &mut impl BufRead, buf: &mut Vec<u8>) -> io::Result<usize> {
    buf.clear();
    let n = reader.take(ROW_LIMIT as u64).read_until(b'\n', buf)?;
    if n == ROW_LIMIT && !buf.ends_with(b"\n") {
        loop {
            let chunk = reader.fill_buf()?;
            if chunk.is_empty() {
                break;
            } // even a large unterminated tail is not a record
            if chunk.contains(&b'\n') {
                return Err(invalid("oversized ledger record"));
            }
            let n = chunk.len();
            reader.consume(n);
        }
    }
    Ok(n)
}

struct Record(Vec<u8>);

impl Write for Record {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > ROW_LIMIT - self.0.len() {
            return Err(invalid("oversized ledger record"));
        }
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// Bind all fields (including candidate and decision) and sequence; detect even valid-JSON damage.
fn encode(seq: u64, event: &Event) -> io::Result<Vec<u8>> {
    let mut row = Record(Vec::new());
    serde_json::to_writer(&mut row, &(seq, event))?;
    let sum = Sha256::digest(&row.0);
    row.0.pop();
    writeln!(row, ",\"{sum:x}\"]")?;
    Ok(row.0)
}

impl Ledger {
    /// `root` must already be a private directory. No native artifacts are imported on bootstrap.
    /// Legacy (wire 2) store: the identity must not carry seed source fields.
    pub fn bootstrap(root: &Path, identity: Identity) -> io::Result<Self> {
        if !identity.valid() || identity.wire3() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid seed identity"));
        }
        let rows = encode(1, &Event::OperatorBootstrap { identity: identity.clone() })?;
        Self::bootstrap_rows(root, identity, rows, None)
    }

    /// Fresh wire 3 store: row 1 is the transfer contract marker, row 2 the bootstrap identity,
    /// which must carry the exact seed source length and hash.
    pub fn bootstrap_wire3(root: &Path, identity: Identity, source: &File) -> io::Result<Self> {
        if !identity.valid() || !identity.wire3() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid seed identity"));
        }
        let mut rows = encode(1, &Event::TransferContract { version: TRANSFER_CONTRACT })?;
        rows.extend(encode(2, &Event::OperatorBootstrap { identity: identity.clone() })?);
        Self::bootstrap_rows(root, identity, rows, Some(source))
    }

    fn bootstrap_rows(root: &Path, identity: Identity, rows: Vec<u8>, source: Option<&File>) -> io::Result<Self> {
        let lock = root_lock(root)?;
        let dir = anchor(&lock);
        let control = dir.join("control");
        if let Err(e) = fs::symlink_metadata(&control) {
            if e.kind() != io::ErrorKind::NotFound {
                return Err(e);
            }
            // The very first mkdir binds an interrupted bootstrap to these exact rows: contract
            // marker (if any), seed IR hash, seed source descriptor and grants.
            let name = format!(".bootstrap-{}", digest(&rows));
            let stage = dir.join(&name);
            for entry in fs::read_dir(&dir)? {
                if entry?.file_name() != name.as_str() {
                    return Err(io::Error::new(io::ErrorKind::InvalidInput, "unmarked nonempty store"));
                }
            }
            match mkdir(&stage) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                r => r?,
            }
            let staging = private(directory(&stage)?, true)?;
            lock.sync_all()?;
            for entry in fs::read_dir(&stage)? {
                if !matches!(
                    entry?.file_name().to_str(),
                    Some("objects" | "ledger.ndjson")
                ) {
                    return Err(invalid("invalid bootstrap staging"));
                }
            }
            let objects = stage.join("objects");
            match mkdir(&objects) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                r => r?,
            }
            let objects = private(directory(&objects)?, true)?;
            let artifact = identity.seed_artifact();
            remove_staging(&anchor(&objects).join(".writing"))?;
            for entry in fs::read_dir(anchor(&objects))? {
                let name = entry?.file_name();
                if artifact.as_ref().is_none_or(|a| name != a.sha256.as_str()) {
                    return Err(invalid("unexpected bootstrap object"));
                }
            }
            if let Some((source, artifact)) = source.zip(artifact) {
                publish_object(&objects, File::open(anchor(source))?, &artifact, || Ok(()))?;
            }
            objects.sync_all()?;
            let path = stage.join("ledger.ndjson");
            let mut f = match data_file(&path, true, true) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    data_file(&path, true, false)?
                }
                r => r?,
            };
            let mut prefix = Vec::new();
            (&mut f)
                .take(rows.len() as u64 + 1)
                .read_to_end(&mut prefix)?;
            if !rows.starts_with(&prefix) {
                return Err(invalid("damaged bootstrap identity"));
            }
            f.write_all(&rows[prefix.len()..])?;
            f.sync_all()?;
            staging.sync_all()?;
            fs::rename(stage, &control)?;
        }
        Self::recover(lock, &identity.cell, Some(&identity))
    }

    pub fn reopen(root: &Path, cell: &str) -> io::Result<Self> {
        Self::recover(root_lock(root)?, cell, None)
    }

    pub(crate) fn reopen_held(&mut self) -> io::Result<()> {
        // The duplicated descriptor shares this exclusive lock; retain it even
        // when replay fails and the monitor must leave the ledger unavailable.
        let mut recovered =
            Self::recover(self.root_lock.try_clone()?, &self.identity.cell, Some(&self.identity))?;
        recovered.hook = self.hook;
        *self = recovered;
        Ok(())
    }

    fn recover(lock: File, cell: &str, expected: Option<&Identity>) -> io::Result<Self> {
        let dir = anchor(&lock);
        for entry in fs::read_dir(&dir)? {
            match entry?.file_name().to_str() {
                Some("control") => (),
                Some("cell") => {
                    private(directory(&dir.join("cell"))?, true)?;
                }
                _ => return Err(invalid("unexpected managed store entry")),
            }
        }
        let control = private(directory(&dir.join("control"))?, true)?;
        let path = anchor(&control);
        let objects = private(directory(&path.join("objects")).map_err(required_file)?, true)?;
        let journal = data_file(&path.join("ledger.ndjson"), true, false).map_err(required_file)?;
        let mut reader = BufReader::new(&journal);
        let mut buf = Vec::new();
        let mut pos = read_row(&mut reader, &mut buf)? as u64;
        let mut seq = 1;
        let mut event = decode(&buf, seq)?;
        // A fresh wire 3 store records the sticky marker before its bootstrap identity.
        let contract_seq = match event {
            Event::TransferContract { version: TRANSFER_CONTRACT } => {
                pos += read_row(&mut reader, &mut buf)? as u64;
                seq = 2;
                event = decode(&buf, seq)?;
                Some(1)
            }
            Event::TransferContract { .. } => return Err(invalid("unsupported transfer contract")),
            _ => None,
        };
        let Event::OperatorBootstrap { identity } = event else {
            return Err(invalid("missing managed identity"));
        };
        // Seed source fields exist exactly in a wire 3 bootstrap preceded by the marker.
        if !identity.valid() || identity.wire3() != contract_seq.is_some() {
            return Err(invalid("invalid managed identity"));
        }
        if identity.cell != cell {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "wrong managed cell"));
        }
        if expected.is_some_and(|e| e != &identity) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "seed identity mismatch"));
        }
        if let Some(artifact) = identity.seed_artifact() {
            open_source(&objects, &artifact.sha256, Some(artifact.length)).map_err(corrupt_source)?;
        }
        let mut ledger = Self {
            root_lock: lock,
            objects,
            journal: journal.try_clone()?,
            identity,
            root_commit: None,
            contract_seq,
            latest_committed: None,
            first_backoff: false,
            seq,
            entries: BTreeMap::new(),
            index_budget: index_budget()?,
            index_charge: 0,
            pending: None,
            dispatching: None,
            budget: RestartBudget::default(),
            uncertain: AtomicBool::new(false),
            hook: |_| Ok(()),
        };
        let torn = loop {
            let n = read_row(&mut reader, &mut buf)?;
            if n == 0 {
                break false;
            }
            if !buf.ends_with(b"\n") {
                break true;
            }
            let event = decode(&buf, ledger.seq + 1)?;
            if let Event::AgentSubmit { intent } = &event {
                let (source, _) = open_source(&ledger.objects, &intent.source_hash, intent.source_length)
                    .map_err(corrupt_source)?;
                if proposal_id(cell, intent.base_commit, &intent.base_ir_hash, &intent.nonce, source)? != intent.proposal_id {
                    return Err(invalid("proposal identity mismatch"));
                }
            }
            let charge = ledger.next_index_charge(&event, n, false)?;
            ledger.apply(event).map_err(|_| invalid("impossible ledger transition"))?;
            ledger.index_charge = charge;
            ledger.seq += 1;
            pos += n as u64;
        };
        ledger.root_lock.sync_all()?;
        control.sync_all()?;
        if torn {
            journal.set_len(pos)?;
            // The shared file offset is still past the repaired end.
            ledger.journal.seek(io::SeekFrom::End(0))?;
        }
        ledger.journal.sync_all()?;
        if ledger.transfer_contract() {
            ledger.collect_orphans()?;
            if ledger.dispatching.is_none() { ledger.release_receipt_space(); }
        } else {
            remove_staging(&anchor(&ledger.objects).join(".writing"))?;
            ledger.objects.sync_all()?;
        }
        Ok(ledger)
    }

    pub fn identity(&self) -> &Identity {
        &self.identity
    }
    pub(crate) fn root_commit(&self) -> Option<u64> {
        self.root_commit
    }

    fn collect_orphans(&self) -> io::Result<()> {
        let objects = anchor(&self.objects);
        remove_staging(&objects.join(".writing"))?;
        let mut referenced: BTreeSet<_> = self.entries.values().map(|e| e.intent.source_hash.as_str()).collect();
        referenced.extend(self.identity.seed_source_hash.as_ref().map(Hash::as_str));
        for entry in fs::read_dir(&objects)? {
            let entry = entry?;
            let name = entry.file_name();
            if let Some(hex) = name.to_str()
                && hex.parse::<Hash>().is_ok()
                && !referenced.contains(hex)
            {
                fs::remove_file(entry.path())?;
            }
        }
        self.objects.sync_all()
    }

    /// Whether the sticky wire 3 transfer contract marker is durable in this ledger.
    pub fn transfer_contract(&self) -> bool {
        self.contract_seq.is_some_and(|marker| marker <= self.seq)
    }

    /// Upgrade a legacy store to the wire 3 transfer contract. Call under the owner lock after
    /// the bootstrap root has been acknowledged and any uncertain dispatch reconciled.
    /// Idempotent once the marker is durable; otherwise writes nothing on refusal.
    pub fn enable_transfer_contract(&mut self) -> io::Result<()> {
        self.ready()?;
        if self.transfer_contract() {
            return Ok(());
        }
        if self.root_commit.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "transfer contract requires an acknowledged bootstrap root",
            ));
        }
        if self.dispatching.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "transfer contract requires a reconciled dispatch",
            ));
        }
        self.append(Event::TransferContract { version: TRANSFER_CONTRACT })
    }
    pub(crate) fn latest_committed(&self) -> Option<(&Hash, u64, u64)> {
        self.latest_committed.as_ref().map(|(commit, generation, id)| (id, *commit, *generation))
    }

    pub(crate) fn intent_facts(&self, id: &Hash) -> io::Result<(u64, &Hash, &VerifyResult)> {
        self.ready()?;
        let intent = &self.entries.get(id).ok_or_else(unknown)?.intent;
        Ok((intent.base_commit, &intent.base_ir_hash, &intent.checked))
    }

    pub(crate) fn acknowledge_root(&mut self, commit_id: u64) -> io::Result<()> {
        self.append(Event::SupervisorRoot { commit_id })
    }

    pub(crate) fn first_backoff(&self) -> bool {
        self.first_backoff
    }

    pub(crate) fn arm_first_backoff(&mut self) -> io::Result<()> {
        self.append(Event::SupervisorFirstBackoff)
    }

    pub fn restart_budget(&self) -> io::Result<RestartBudget> {
        self.ready()?;
        Ok(self.budget)
    }
    pub fn record_restart(&mut self, event: RestartEvent) -> io::Result<()> {
        self.append(Event::Restart { event })
    }
    pub fn dispatching(&self) -> io::Result<Option<&Hash>> {
        self.ready()?;
        Ok(self.dispatching.as_ref())
    }
    pub fn pending(&self) -> io::Result<Option<&Hash>> {
        self.ready()?;
        Ok(self.pending.as_ref())
    }

    /// Per-instance test/qualification hook. Errors after the append starts require exclusive recovery.
    pub fn set_write_hook(&mut self, hook: fn(Boundary) -> io::Result<()>) {
        self.hook = hook;
    }
    pub(crate) fn is_uncertain(&self) -> bool {
        self.uncertain.load(Ordering::Relaxed)
    }
    fn ready(&self) -> io::Result<()> {
        if self.is_uncertain() {
            Err(io::Error::other("managed ledger needs exclusive recovery"))
        } else {
            Ok(())
        }
    }
    pub fn proposal(&self, id: &Hash) -> io::Result<&Receipt> {
        self.ready()?;
        Ok(&self.entries.get(id).ok_or_else(unknown)?.receipt)
    }
    pub fn review_file(&self, id: &Hash) -> io::Result<(File, Approval, Decision)> {
        self.ready()?;
        let e = self.entries.get(id).ok_or_else(unknown)?;
        let (file, patch) = open_source(&self.objects, &e.intent.source_hash, e.intent.source_length).map_err(|error| {
            self.uncertain.store(true, Ordering::Relaxed);
            corrupt_source(error)
        })?;
        let approval = Approval {
            proposal_id: id.clone(),
            patch,
            base_commit: e.intent.base_commit,
            base_ir_hash: e.intent.base_ir_hash.clone(),
            candidate_ir_hash: e.intent.checked.ir_hash.clone(),
            added_caps: e.intent.checked.added_caps.clone(),
        };
        Ok((file, approval, e.decision))
    }

    pub fn review(&self, id: &Hash) -> io::Result<ReviewResult> {
        let (file, approval, decision) = self.review_file(id)?;
        if approval.patch.length > SOURCE_LIMIT as u64 {
            return Err(io::Error::new(io::ErrorKind::FileTooLarge, "proposal source exceeds the inline limit"));
        }
        let mut source = String::new();
        file.take(approval.patch.length).read_to_string(&mut source)?;
        Ok(ReviewResult {
            source,
            cell: self.identity.cell.clone(),
            base_commit: approval.base_commit,
            base_ir_hash: approval.base_ir_hash,
            candidate_ir_hash: approval.candidate_ir_hash,
            added_caps: approval.added_caps,
            decision,
        })
    }

    /// Caller supplies the verifier's candidate and sorted capability delta, not agent metadata.
    pub fn submit(&mut self, p: &SubmitParams, checked: VerifyResult) -> io::Result<Publication> {
        if p.source.len() > SOURCE_LIMIT {
            return Err(invalid("oversized inline proposal source"));
        }
        let artifact = Artifact::of(p.source.as_bytes());
        let intent = Intent {
            proposal_id: p.proposal_id(&self.identity.cell),
            base_commit: p.base_commit,
            base_ir_hash: p.base_ir_hash.clone(),
            nonce: p.nonce.clone(),
            source_hash: artifact.sha256.clone(),
            source_length: self.contract_seq.map(|_| artifact.length),
            checked,
        };
        self.publish_intent(intent, p.source.as_bytes(), &artifact)
    }

    /// A sealed wire 3 patch. Reopen the descriptor to obtain an independent read offset.
    pub fn submit_file(&mut self, base_commit: u64, base_ir_hash: &Hash, nonce: &Nonce,
        patch: (&File, &Artifact), checked: VerifyResult) -> io::Result<Publication>
    {
        self.ready()?;
        if !self.transfer_contract() {
            return Err(invalid("file proposal requires the transfer contract"));
        }
        let (file, artifact) = patch;
        let mut file = File::open(anchor(file))?;
        let intent = Intent {
            proposal_id: proposal_id(&self.identity.cell, base_commit, base_ir_hash, nonce, (&mut file).take(artifact.length))?,
            base_commit,
            base_ir_hash: base_ir_hash.clone(),
            nonce: nonce.clone(),
            source_hash: artifact.sha256.clone(),
            source_length: Some(artifact.length),
            checked,
        };
        file.rewind()?;
        self.publish_intent(intent, file, artifact)
    }

    fn publish_intent(&mut self, intent: Intent, source: impl Read, artifact: &Artifact) -> io::Result<Publication> {
        self.ready()?;
        let id = intent.proposal_id.clone();
        if let Some(e) = self.entries.get(&id) {
            return Ok(Publication::Existing(e.receipt.clone()));
        }
        if !sorted(&intent.checked.added_caps) {
            return Err(invalid("invalid verified proposal"));
        }
        self.check_base(intent.base_commit, &intent.base_ir_hash)?;
        self.free_slot(intent.checked.added_caps.is_empty())?;
        let event = Event::AgentSubmit { intent };
        let row = encode(self.seq + 1, &event)?;
        let new = publish_object(&self.objects, source, artifact, || (self.hook)(Boundary::BeforeObjectRename))?;
        if let Err(e) = self.store_row(event, &row) {
            // An uncertain append may already reference the object. Only exclusive replay
            // can decide whether to retain it in that case.
            if new && !self.is_uncertain() {
                let _ = remove_staging(&anchor(&self.objects).join(artifact.sha256.as_str()));
                let _ = self.objects.sync_all();
            }
            return Err(e);
        }
        Ok(Publication::Recorded(self.proposal(&id)?.clone()))
    }

    /// Call only after rechecking the live base, candidate and cap delta under the mutation gate.
    pub fn approve(&mut self, id: &Hash) -> io::Result<Publication> {
        self.decide(id, Event::OperatorApprove { id: id.clone() })
    }
    pub fn deny(&mut self, id: &Hash) -> io::Result<Publication> {
        self.decide(id, Event::OperatorDeny { id: id.clone() })
    }
    pub fn reject_recheck(&mut self, id: &Hash, error: RpcError) -> io::Result<Publication> {
        self.decide(
            id,
            Event::OperatorRecheckFailed {
                id: id.clone(),
                error,
            },
        )
    }
    fn decide(&mut self, id: &Hash, event: Event) -> io::Result<Publication> {
        let old = self.proposal(id)?;
        if !matches!(old, Receipt::Pending { .. }) {
            return Ok(Publication::Existing(old.clone()));
        }
        self.append(event)?;
        Ok(Publication::Recorded(self.proposal(id)?.clone()))
    }
    /// Host outcome or exclusive recovery evidence, with only public wire error details.
    pub fn finish(&mut self, receipt: Receipt) -> io::Result<()> {
        self.append(Event::SupervisorFinish { receipt })
    }

    fn append(&mut self, event: Event) -> io::Result<()> {
        self.ready()?;
        let row = encode(self.seq + 1, &event)?;
        self.store_row(event, &row)
    }

    pub(crate) fn index_budget(&self) -> u64 { self.index_budget }

    fn next_index_charge(&self, event: &Event, row_len: usize, reserve_finish: bool) -> io::Result<u64> {
        let charge = self.index_charge.saturating_add(index_delta(event, row_len));
        let bounded = self.transfer_contract() || matches!(event, Event::TransferContract { .. });
        let reserve = if reserve_finish { ROW_LIMIT as u64 + INDEX_ENTRY_OVERHEAD } else { 0 };
        if bounded && charge.saturating_add(reserve) > self.index_budget {
            return Err(io::Error::new(io::ErrorKind::OutOfMemory, "managed ledger index budget exhausted"));
        }
        Ok(charge)
    }

    /// Keep a full terminal record's blocks available through host dispatch and recovery.
    /// KEEP_SIZE leaves the bytes and visible EOF unchanged until the normal append.
    fn reserve_receipt_space(&self, decision_bytes: usize) -> io::Result<()> {
        let offset = libc::off_t::try_from(self.journal.metadata()?.len()).map_err(io::Error::other)?;
        let len = (decision_bytes + ROW_LIMIT) as libc::off_t;
        // SAFETY: this ledger owns the descriptor and exclusively controls the append offset.
        if unsafe { libc::fallocate(self.journal.as_raw_fd(), libc::FALLOC_FL_KEEP_SIZE, offset, len) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    fn release_receipt_space(&self) {
        let Ok(metadata) = self.journal.metadata() else { return };
        let Ok(offset) = libc::off_t::try_from(metadata.len()) else { return };
        // SAFETY: the hole starts at EOF and can never cover published journal bytes.
        unsafe {
            libc::fallocate(self.journal.as_raw_fd(), libc::FALLOC_FL_KEEP_SIZE | libc::FALLOC_FL_PUNCH_HOLE,
                offset, (2 * ROW_LIMIT) as libc::off_t);
        }
    }

    fn store_row(&mut self, event: Event, row: &[u8]) -> io::Result<()> {
        (self.hook)(Boundary::BeforeAppend)?;
        let marked = self.transfer_contract();
        let direct = matches!(&event, Event::AgentSubmit { intent } if intent.checked.added_caps.is_empty());
        let dispatch = marked && (direct || matches!(event, Event::OperatorApprove { .. }));
        let charge = self.next_index_charge(&event, row.len(), dispatch)?;
        if dispatch {
            self.free_slot(true)?;
            self.reserve_receipt_space(row.len())?;
        }
        let finish = marked && matches!(event, Event::SupervisorFinish { .. });
        self.apply(event)?;
        // The new in-memory projection is invisible until the complete line is known durable.
        *self.uncertain.get_mut() = true;
        self.journal.write_all(row)?;
        (self.hook)(Boundary::BeforeSync)?;
        self.journal.sync_all()?;
        (self.hook)(Boundary::AfterSync)?;
        self.seq += 1;
        self.index_charge = charge;
        *self.uncertain.get_mut() = false;
        if finish { self.release_receipt_space(); }
        Ok(())
    }
    fn check_base(&self, commit_id: u64, ir: &Hash) -> io::Result<()> {
        let head = self
            .latest_committed
            .as_ref()
            .map(|(commit, _, id)| (*commit, &self.entries[id].intent.checked.ir_hash))
            .or_else(|| self.root_commit.map(|id| (id, &self.identity.seed_hash)));
        if commit_id == 0 || head.is_some_and(|head| head != (commit_id, ir)) {
            return Err(invalid("intent does not match the durable base"));
        }
        Ok(())
    }

    fn free_slot(&self, direct: bool) -> io::Result<()> {
        if (if direct {
            &self.dispatching
        } else {
            &self.pending
        })
        .is_some()
        {
            Err(busy())
        } else {
            Ok(())
        }
    }
    // Shared by replay and publication. Check each transition completely before changing the index.
    fn apply(&mut self, event: Event) -> io::Result<()> {
        match event {
            Event::OperatorBootstrap { .. } => return Err(invalid("duplicate bootstrap")),
            // A legacy upgrade: once, after the root, with no dispatch in flight.
            Event::TransferContract { version: TRANSFER_CONTRACT }
                if self.contract_seq.is_none()
                    && self.root_commit.is_some()
                    && self.dispatching.is_none() =>
            {
                self.contract_seq = Some(self.seq + 1);
            }
            Event::TransferContract { .. } => return Err(invalid("invalid transfer contract")),
            Event::SupervisorRoot { commit_id } => {
                if self.root_commit.is_some() || commit_id == 0 {
                    return Err(invalid("invalid managed root commit"));
                }
                self.root_commit = Some(commit_id);
            }
            Event::SupervisorFirstBackoff if !self.first_backoff && self.budget.attempts == 0 => {
                self.first_backoff = true;
            }
            Event::SupervisorFirstBackoff => return Err(invalid("invalid first restart backoff")),
            Event::AgentSubmit { intent } => {
                let id = &intent.proposal_id;
                if self.entries.contains_key(id)
                    || !sorted(&intent.checked.added_caps)
                    || intent.source_length.is_some() != self.contract_seq.is_some()
                {
                    return Err(invalid("duplicate or invalid intent"));
                }
                self.check_base(intent.base_commit, &intent.base_ir_hash)?;
                let direct = intent.checked.added_caps.is_empty();
                self.free_slot(direct)?;
                let (decision, receipt) = if direct {
                    self.dispatching = Some(id.clone());
                    (
                        Decision::NotRequired,
                        Receipt::Dispatching {
                            proposal_id: id.clone(),
                        },
                    )
                } else {
                    self.pending = Some(id.clone());
                    (
                        Decision::Pending,
                        Receipt::Pending {
                            proposal_id: id.clone(),
                        },
                    )
                };
                self.entries.insert(
                    id.clone(),
                    Entry {
                        intent,
                        decision,
                        receipt,
                    },
                );
            }
            Event::OperatorApprove { ref id }
            | Event::OperatorDeny { ref id }
            | Event::OperatorRecheckFailed { ref id, .. } => {
                if self.pending.as_ref() != Some(id) {
                    return Err(invalid("decision without pending intent"));
                }
                let (decision, receipt) = match event {
                    Event::OperatorApprove { .. } => {
                        self.free_slot(true)?;
                        let intent = &self.entries.get(id).expect("indexed pending intent").intent;
                        self.check_base(intent.base_commit, &intent.base_ir_hash)?;
                        self.dispatching = Some(id.clone());
                        (
                            Decision::Approved,
                            Receipt::Dispatching {
                                proposal_id: id.clone(),
                            },
                        )
                    }
                    Event::OperatorDeny { .. } => (
                        Decision::Denied,
                        Receipt::Denied {
                            proposal_id: id.clone(),
                            error: RpcError::with_reason(
                                "E_CAP_NOT_GRANTED",
                                "Operator denied the requested capabilities",
                                "denied",
                            ),
                        },
                    ),
                    Event::OperatorRecheckFailed { error, .. }
                        if definitive(&error) && error.code != "E_CELL_BUSY" =>
                    {
                        (
                            Decision::Approved,
                            Receipt::Failed {
                                proposal_id: id.clone(),
                                error,
                            },
                        )
                    }
                    Event::OperatorRecheckFailed { .. } => {
                        return Err(invalid("inconclusive approval recheck"))
                    }
                    _ => unreachable!(),
                };
                let e = self.entries.get_mut(id).expect("indexed pending intent");
                e.decision = decision;
                e.receipt = receipt;
                self.pending = None;
            }
            Event::SupervisorFinish { receipt } => {
                let id = receipt.proposal_id();
                if self.dispatching.as_ref() != Some(id) {
                    return Err(invalid("outcome without dispatch"));
                }
                let e = self.entries.get_mut(id).expect("indexed dispatch");
                match &receipt {
                    Receipt::Committed {
                        commit_id,
                        generation,
                        ..
                    } if *commit_id > e.intent.base_commit
                        && *generation > self.latest_committed.as_ref().map_or(0, |h| h.1) =>
                    {
                        self.latest_committed = Some((*commit_id, *generation, id.clone()));
                    }
                    Receipt::Failed { error, .. } | Receipt::NotCommitted { error, .. }
                        if definitive(error) => (),
                    _ => return Err(invalid("invalid dispatch outcome")),
                }
                self.dispatching = None;
                e.receipt = receipt;
            }
            Event::Restart { event } => match event {
                RestartEvent::Attempt if self.budget.attempts < 3 => {
                    self.first_backoff = false;
                    self.budget.attempts += 1;
                }
                RestartEvent::Latch if self.budget.attempts == 3 && !self.budget.crash_loop => {
                    self.budget.crash_loop = true
                }
                RestartEvent::OperatorReset => {
                    self.first_backoff = false;
                    self.budget = RestartBudget::default();
                }
                RestartEvent::HealthyReset if !self.budget.crash_loop => {
                    self.budget = RestartBudget::default()
                }
                _ => return Err(invalid("invalid restart transition")),
            },
        }
        Ok(())
    }
}

fn decode(line: &[u8], expected: u64) -> io::Result<Event> {
    let (seq, event, _): (u64, Event, Hash) =
        serde_json::from_slice(line).map_err(|_| invalid("invalid ledger record"))?;
    if seq != expected || encode(seq, &event)? != line {
        return Err(invalid("invalid ledger sequence or digest"));
    }
    Ok(event)
}
