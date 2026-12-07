//! Single-writer managed control journal (§8.5.1). Never writes the host's `cell/`.
use crate::managed_wire::{
    Decision, Hash, Nonce, Receipt, ReviewResult, RpcError, SOURCE_LIMIT, SubmitParams,
    VerifyResult,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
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

fn read_source(objects: &File, hash: &Hash) -> io::Result<String> {
    let f = data_file(&anchor(objects).join(hash.as_str()), false, false)?;
    let mut text = String::new();
    f.take((SOURCE_LIMIT + 1) as u64)
        .read_to_string(&mut text)?;
    if text.len() > SOURCE_LIMIT || digest(text.as_bytes()) != *hash {
        return Err(invalid("invalid source object"));
    }
    Ok(text)
}

// Leave space for the journal envelope around the largest public terminal error.
const ROW_LIMIT: usize = crate::managed_wire::RESPONSE_FRAME_LIMIT + 4096;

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
        Self::bootstrap_rows(root, identity, rows)
    }

    /// Fresh wire 3 store: row 1 is the transfer contract marker, row 2 the bootstrap identity,
    /// which must carry the exact seed source length and hash.
    pub fn bootstrap_wire3(root: &Path, identity: Identity) -> io::Result<Self> {
        if !identity.valid() || !identity.wire3() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid seed identity"));
        }
        let mut rows = encode(1, &Event::TransferContract { version: TRANSFER_CONTRACT })?;
        rows.extend(encode(2, &Event::OperatorBootstrap { identity: identity.clone() })?);
        Self::bootstrap_rows(root, identity, rows)
    }

    fn bootstrap_rows(root: &Path, identity: Identity, rows: Vec<u8>) -> io::Result<Self> {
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
            private(directory(&objects)?, true)?.sync_all()?;
            if fs::read_dir(&objects)?.next().is_some() {
                return Err(invalid("nonempty bootstrap objects"));
            }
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
                let source = read_source(&ledger.objects, &intent.source_hash).map_err(required_file)?;
                if intent.source_length.is_some_and(|n| n != source.len() as u64) {
                    return Err(invalid("intent source length mismatch"));
                }
                let params = SubmitParams {
                    base_commit: intent.base_commit,
                    base_ir_hash: intent.base_ir_hash.clone(),
                    nonce: intent.nonce.clone(),
                    source,
                };
                if params.proposal_id(cell) != intent.proposal_id {
                    return Err(invalid("proposal identity mismatch"));
                }
            }
            ledger
                .apply(event)
                .map_err(|_| invalid("impossible ledger transition"))?;
            ledger.seq += 1;
            pos += n as u64;
        };
        remove_staging(&anchor(&ledger.objects).join(".writing"))?;
        ledger.root_lock.sync_all()?;
        control.sync_all()?;
        ledger.objects.sync_all()?;
        if torn {
            journal.set_len(pos)?;
            // The shared file offset is still past the repaired end.
            ledger.journal.seek(io::SeekFrom::End(0))?;
        }
        ledger.journal.sync_all()?;
        Ok(ledger)
    }

    pub fn identity(&self) -> &Identity {
        &self.identity
    }
    pub(crate) fn root_commit(&self) -> Option<u64> {
        self.root_commit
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
    pub fn review(&self, id: &Hash) -> io::Result<ReviewResult> {
        self.ready()?;
        let e = self.entries.get(id).ok_or_else(unknown)?;
        let source = read_source(&self.objects, &e.intent.source_hash).map_err(|error| {
            self.uncertain.store(true, Ordering::Relaxed);
            io::Error::new(io::ErrorKind::InvalidData, error)
        })?;
        Ok(ReviewResult {
            source,
            cell: self.identity.cell.clone(),
            base_commit: e.intent.base_commit,
            base_ir_hash: e.intent.base_ir_hash.clone(),
            candidate_ir_hash: e.intent.checked.ir_hash.clone(),
            added_caps: e.intent.checked.added_caps.clone(),
            decision: e.decision,
        })
    }

    fn object(&self, source: &str, hash: &Hash) -> io::Result<()> {
        let dir = anchor(&self.objects);
        match read_source(&self.objects, hash) {
            Ok(existing) if existing == source => return self.objects.sync_all(),
            Ok(_) => return Err(invalid("conflicting source object")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        let tmp = dir.join(".writing");
        // A killed writer may leave its unreferenced temp. Never follow it or reuse its inode.
        remove_staging(&tmp)?;
        let stage = || -> io::Result<()> {
            let mut file = data_file(&tmp, true, true)?;
            file.write_all(source.as_bytes())?;
            file.sync_all()?;
            (self.hook)(Boundary::BeforeObjectRename)?;
            fs::rename(&tmp, dir.join(hash.as_str()))?;
            self.objects.sync_all()
        };
        let result = stage();
        if result.is_err() {
            let _ = remove_staging(&tmp);
        }
        result
    }

    /// Caller supplies the verifier's candidate and sorted capability delta, not agent metadata.
    pub fn submit(&mut self, p: &SubmitParams, checked: VerifyResult) -> io::Result<Publication> {
        self.ready()?;
        if p.source.len() > SOURCE_LIMIT {
            return Err(invalid("oversized proposal source"));
        }
        let id = p.proposal_id(&self.identity.cell);
        if let Some(e) = self.entries.get(&id) {
            return Ok(Publication::Existing(e.receipt.clone()));
        }
        if !sorted(&checked.added_caps) {
            return Err(invalid("invalid verified proposal"));
        }
        self.check_base(p.base_commit, &p.base_ir_hash)?;
        self.free_slot(checked.added_caps.is_empty())?;
        let source_hash = digest(p.source.as_bytes());
        let event = Event::AgentSubmit {
            intent: Intent {
                proposal_id: id.clone(),
                base_commit: p.base_commit,
                base_ir_hash: p.base_ir_hash.clone(),
                nonce: p.nonce.clone(),
                source_hash: source_hash.clone(),
                source_length: self.contract_seq.map(|_| p.source.len() as u64),
                checked,
            },
        };
        let row = encode(self.seq + 1, &event)?;
        self.object(&p.source, &source_hash)?;
        self.store_row(event, &row)?;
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

    fn store_row(&mut self, event: Event, row: &[u8]) -> io::Result<()> {
        (self.hook)(Boundary::BeforeAppend)?;
        self.apply(event)?;
        // The new in-memory projection is invisible until the complete line is known durable.
        *self.uncertain.get_mut() = true;
        self.journal.write_all(row)?;
        (self.hook)(Boundary::BeforeSync)?;
        self.journal.sync_all()?;
        (self.hook)(Boundary::AfterSync)?;
        self.seq += 1;
        *self.uncertain.get_mut() = false;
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
