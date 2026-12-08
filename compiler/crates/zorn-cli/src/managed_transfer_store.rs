//! The supervisor's private store of public wire 3 transfers (DESIGN.md §8.5.1, "Managed wire 3
//! byte transfers (A87)").
//!
//! Every handle binds an unguessable `transfer_id` to one direction, one endpoint role and the
//! object it was opened for (a pinned source generation, a patch upload with its declared base, or
//! a reviewed proposal). Handles live only in this process: a restart, explicit close or expiry
//! invalidates them and removes their staging.
//!
//! Admission is bounded before any byte is accepted: an open reserves the object's full declared
//! length against the storage budget and takes one in-flight slot, and both are returned only when
//! the last reference to the handle is gone, including the reference an operation keeps on a
//! sealed object it is still using. Chunk work happens under the handle's own lock, so concurrent
//! operations on one handle serialize while other handles proceed. Nothing allocates from peer
//! metadata: a chunk is at most [`CHUNK_MAX`] bytes and was decoded from a bounded frame.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use crate::managed_transfer::{
    Artifact, CHUNK_MAX, Chunk, GetChunk, Kind, PutChunk, TransferError, TransferId, Upload, new_transfer_id,
};
use crate::managed_wire::{Endpoint, Hash};

/// Finite transfer budgets. DESIGN.md leaves the operator's way of choosing them open, so the
/// daemon uses [`Budgets::default`] and in-process tests may choose others.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budgets {
    /// Bytes reserved across all open handles (declared lengths, uploads and pinned reads).
    pub storage: u64,
    /// Open handles, plus admissions that are still being prepared.
    pub in_flight: usize,
    /// A handle that has not been used for this long expires.
    pub idle: Duration,
    /// No handle outlives this, however busy it is.
    pub lifetime: Duration,
}

impl Default for Budgets {
    fn default() -> Self {
        Budgets {
            storage: 256 << 20,
            in_flight: 8,
            idle: Duration::from_secs(120),
            lifetime: Duration::from_secs(30 * 60),
        }
    }
}

/// What a handle was opened for. Lifecycle operations accept a handle only with the binding they
/// expect; a hash or a guessed handle never selects anything else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Binding {
    /// Agent `source_open`: one published generation.
    Source { commit_id: u64, ir_hash: Hash },
    /// Agent `patch_open`: patch bytes declared against this base (not checked at open).
    Patch { base_commit: u64, base_ir_hash: Hash },
    /// Operator `review_open`: the exact persisted patch of one proposal.
    Review { proposal_id: Hash },
}

/// Storage and one in-flight slot, returned on drop.
#[derive(Debug)]
pub struct Reservation {
    bytes: u64,
    counters: Arc<Counters>,
}

impl Reservation {
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.counters.reserved.fetch_sub(self.bytes, Ordering::SeqCst);
        self.counters.slots.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Debug, Default)]
struct Counters {
    reserved: AtomicU64,
    slots: AtomicUsize,
}

enum Body {
    Upload(Upload),
    Download { file: File, artifact: Artifact },
}

struct Handle {
    role: Endpoint,
    binding: Binding,
    created: Instant,
    last_used: Mutex<Instant>,
    body: Mutex<Body>,
    /// Set once by a successful seal: an independent descriptor of the immutable object.
    sealed: OnceLock<(File, Artifact)>,
    _reservation: Reservation,
}

impl Handle {
    fn body(&self) -> MutexGuard<'_, Body> {
        self.body.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// A sealed upload kept alive by the operation that consumes it. Closing or expiring the handle
/// releases only the transfer's own reference; the bytes and their reservation stay until this
/// value is dropped.
pub struct Sealed {
    handle: Arc<Handle>,
}

impl Sealed {
    pub fn file(&self) -> &File {
        &self.handle.sealed.get().expect("a Sealed value exists only after its seal").0
    }

    pub fn artifact(&self) -> &Artifact {
        &self.handle.sealed.get().expect("a Sealed value exists only after its seal").1
    }

    pub fn binding(&self) -> &Binding {
        &self.handle.binding
    }
}

pub struct TransferStore {
    dir: PathBuf,
    budgets: Budgets,
    handles: Mutex<HashMap<TransferId, Arc<Handle>>>,
    counters: Arc<Counters>,
    serial: AtomicU64,
}

fn private_dir(path: &Path) -> io::Result<()> {
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
        _ => (),
    }
    let m = fs::symlink_metadata(path)?;
    // SAFETY: geteuid has no preconditions.
    if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o7777 != 0o700 {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "expected an operator-private 0700 directory"));
    }
    Ok(())
}

impl TransferStore {
    /// Take ownership of `dir` as private staging. Handles never survive their issuer, so
    /// anything left there by a previous daemon is unreferenced and removed.
    pub fn open(dir: &Path, budgets: Budgets) -> io::Result<TransferStore> {
        match fs::remove_dir_all(dir) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => (),
        }
        private_dir(dir)?;
        Ok(TransferStore {
            dir: dir.to_owned(),
            budgets,
            handles: Mutex::new(HashMap::new()),
            counters: Arc::new(Counters::default()),
            serial: AtomicU64::new(0),
        })
    }

    pub fn budgets(&self) -> &Budgets {
        &self.budgets
    }

    /// Open handles and reserved bytes, as currently accounted.
    pub fn usage(&self) -> (usize, u64) {
        (self.counters.slots.load(Ordering::SeqCst), self.counters.reserved.load(Ordering::SeqCst))
    }

    fn table(&self) -> MutexGuard<'_, HashMap<TransferId, Arc<Handle>>> {
        self.handles.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Drop every handle that is idle or past its lifetime.
    pub fn sweep(&self) {
        let now = Instant::now();
        let expired: Vec<Arc<Handle>> = {
            let mut table = self.table();
            let ids: Vec<TransferId> = table.iter()
                .filter(|(_, h)| self.expired(h, now))
                .map(|(id, _)| id.clone())
                .collect();
            ids.iter().filter_map(|id| table.remove(id)).collect()
        };
        // Staging is removed outside the table lock.
        drop(expired);
    }

    fn expired(&self, h: &Handle, now: Instant) -> bool {
        let last = *h.last_used.lock().unwrap_or_else(|p| p.into_inner());
        now.saturating_duration_since(last) >= self.budgets.idle
            || now.saturating_duration_since(h.created) >= self.budgets.lifetime
    }

    /// Reserve `length` bytes and one slot before any staging exists.
    pub fn admit(&self, length: u64) -> Result<Reservation, TransferError> {
        self.sweep();
        let _table = self.table(); // serialize admissions
        let slots = self.counters.slots.load(Ordering::SeqCst);
        if slots >= self.budgets.in_flight {
            return Err(TransferError::limit("in_flight", self.budgets.in_flight as u64));
        }
        let reserved = self.counters.reserved.load(Ordering::SeqCst);
        if reserved > self.budgets.storage || length > self.budgets.storage - reserved {
            return Err(TransferError::limit("storage", self.budgets.storage));
        }
        self.counters.reserved.fetch_add(length, Ordering::SeqCst);
        self.counters.slots.fetch_add(1, Ordering::SeqCst);
        Ok(Reservation { bytes: length, counters: Arc::clone(&self.counters) })
    }

    fn insert(&self, role: Endpoint, binding: Binding, body: Body, reservation: Reservation) -> Result<TransferId, TransferError> {
        let now = Instant::now();
        let handle = Arc::new(Handle {
            role, binding, created: now, last_used: Mutex::new(now), body: Mutex::new(body),
            sealed: OnceLock::new(), _reservation: reservation,
        });
        let mut table = self.table();
        loop {
            let id = new_transfer_id().map_err(|e| TransferError::store(&e))?;
            if !table.contains_key(&id) {
                table.insert(id.clone(), handle);
                return Ok(id);
            }
        }
    }

    fn staging_path(&self, prefix: &str) -> PathBuf {
        self.dir.join(format!("{prefix}-{}", self.serial.fetch_add(1, Ordering::Relaxed)))
    }

    /// Open an upload of `declared` for `role`, reserving its full length first. The staging file
    /// is removed with the handle unless an operation still holds the sealed object.
    pub fn open_upload(&self, role: Endpoint, binding: Binding, declared: Artifact, kind: Kind) -> Result<TransferId, TransferError> {
        let reservation = self.admit(declared.length)?;
        let upload = Upload::create(&self.staging_path("upload"), declared, kind).map_err(|e| TransferError::store(&e))?;
        self.insert(role, binding, Body::Upload(upload), reservation)
    }

    /// A fresh private file for a pinned read. It is unlinked at once, so its descriptor is the
    /// only reference and nothing else can name or replace it. `length` bytes are allocated up
    /// front where the filesystem supports it, so filling it later cannot run out of space.
    pub fn pin_file(&self, length: u64) -> io::Result<File> {
        let path = self.staging_path("pin");
        let file = OpenOptions::new().read(true).write(true).create_new(true).mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(&path)?;
        fs::remove_file(&path)?;
        if length > 0 {
            let len = libc::off_t::try_from(length).map_err(|_| io::Error::from(io::ErrorKind::FileTooLarge))?;
            // SAFETY: a valid descriptor this function owns.
            match unsafe { libc::posix_fallocate(file.as_raw_fd(), 0, len) } {
                0 | libc::EOPNOTSUPP | libc::EINVAL => (),
                e => return Err(io::Error::from_raw_os_error(e)),
            }
        }
        Ok(file)
    }

    /// Publish a pinned, already validated immutable object for reading by `role`.
    pub fn open_download(&self, role: Endpoint, binding: Binding, reservation: Reservation, file: File, artifact: Artifact)
        -> Result<TransferId, TransferError>
    {
        if reservation.bytes < artifact.length {
            return Err(TransferError::limit("storage", self.budgets.storage));
        }
        self.insert(role, binding, Body::Download { file, artifact }, reservation)
    }

    /// The handle, if it exists and belongs to `role`; anything else is unknown. Using a handle
    /// counts as activity.
    fn scoped(&self, role: Endpoint, id: &TransferId) -> Result<Arc<Handle>, TransferError> {
        self.sweep();
        let table = self.table();
        let handle = table.get(id).filter(|h| h.role == role).cloned().ok_or_else(TransferError::unknown)?;
        *handle.last_used.lock().unwrap_or_else(|p| p.into_inner()) = Instant::now();
        Ok(handle)
    }

    pub fn get_chunk(&self, role: Endpoint, p: &GetChunk) -> Result<Chunk, TransferError> {
        let handle = self.scoped(role, &p.transfer_id)?;
        let body = handle.body();
        let Body::Download { file, artifact } = &*body else {
            return Err(TransferError::state("wrong_direction", None));
        };
        if p.length == 0 || p.length > CHUNK_MAX || p.offset > artifact.length || p.length > artifact.length - p.offset {
            return Err(TransferError::state("range", None));
        }
        let mut bytes = vec![0u8; p.length as usize];
        file.read_exact_at(&mut bytes, p.offset).map_err(|e| TransferError::store(&e))?;
        Ok(Chunk::new(p.offset, &bytes))
    }

    fn upload<T>(&self, role: Endpoint, id: &TransferId, op: impl FnOnce(&Handle, &mut Upload) -> T) -> Result<T, TransferError> {
        let handle = self.scoped(role, id)?;
        let mut body = handle.body();
        match &mut *body {
            Body::Upload(upload) => Ok(op(&handle, upload)),
            Body::Download { .. } => Err(TransferError::state("wrong_direction", None)),
        }
    }

    /// `put_chunk`: the accepted prefix length, also after an identical duplicate.
    pub fn put_chunk(&self, role: Endpoint, p: &PutChunk) -> Result<u64, TransferError> {
        self.upload(role, &p.transfer_id, |_, upload| upload.put(&p.chunk))?
    }

    /// `put_status`: `(next_offset, sealed)`.
    pub fn put_status(&self, role: Endpoint, id: &TransferId) -> Result<(u64, bool), TransferError> {
        self.upload(role, id, |_, upload| upload.status())
    }

    /// `put_seal`. A failed whole-object check discards the upload and its handle.
    pub fn put_seal(&self, role: Endpoint, id: &TransferId) -> Result<Artifact, TransferError> {
        let sealed = self.upload(role, id, |handle, upload| {
            let artifact = upload.seal()?;
            if handle.sealed.get().is_none() {
                let file = upload.sealed_file().expect("sealed").try_clone().map_err(|e| (TransferError::store(&e), false))?;
                let _ = handle.sealed.set((file, artifact.clone()));
            }
            Ok(artifact)
        })?;
        match sealed {
            Ok(artifact) => Ok(artifact),
            Err((e, discarded)) => {
                if discarded {
                    self.discard(id);
                }
                Err(e)
            }
        }
    }

    fn discard(&self, id: &TransferId) {
        let removed = self.table().remove(id);
        drop(removed);
    }

    /// `transfer_close`: idempotent for a well-formed ID; another role's handle is untouched.
    pub fn close(&self, role: Endpoint, id: &TransferId) {
        let removed = {
            let mut table = self.table();
            match table.get(id) {
                Some(h) if h.role == role => table.remove(id),
                _ => None,
            }
        };
        drop(removed);
    }

    /// The sealed object of `role`'s upload handle, checked in the specified order: scope first,
    /// then direction, then state. The caller checks the binding it requires.
    pub fn sealed(&self, role: Endpoint, id: &TransferId) -> Result<Sealed, TransferError> {
        let handle = self.scoped(role, id)?;
        {
            let body = handle.body();
            let Body::Upload(upload) = &*body else {
                return Err(TransferError::state("wrong_direction", None));
            };
            if handle.sealed.get().is_none() {
                return Err(TransferError::state("incomplete", Some(upload.status().0)));
            }
        }
        Ok(Sealed { handle })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::managed_transfer::digest;

    fn store(budgets: Budgets) -> (TransferStore, PathBuf) {
        let dir = std::env::temp_dir().join(format!("zorn-tstore-{}-{}", std::process::id(), new_transfer_id().unwrap()));
        (TransferStore::open(&dir, budgets).unwrap(), dir)
    }

    fn patch() -> Binding {
        Binding::Patch { base_commit: 1, base_ir_hash: digest(b"base") }
    }

    #[test]
    fn handles_are_scoped_accounted_and_released_by_the_last_reference() {
        let text = "Aé𐐷\n".as_bytes();
        let artifact = Artifact::of(text);
        let (s, dir) = store(Budgets { storage: artifact.length, in_flight: 2, ..Budgets::default() });
        let id = s.open_upload(Endpoint::Agent, patch(), artifact.clone(), Kind::Text).unwrap();
        assert_eq!(s.usage(), (1, artifact.length));
        let e = s.open_upload(Endpoint::Agent, patch(), Artifact::of(b"x"), Kind::Text).unwrap_err();
        assert_eq!((e.0.code.as_str(), &e.0.details["resource"]), ("E_TRANSFER_LIMIT", &"storage".into()));
        let op = |r| s.put_status(r, &id).map_err(|e| e.reason().unwrap().to_owned());
        assert_eq!(op(Endpoint::Operator).unwrap_err(), "unknown_transfer");
        assert_eq!(s.get_chunk(Endpoint::Agent, &GetChunk { transfer_id: id.clone(), offset: 0, length: 1 })
            .unwrap_err().reason(), Some("wrong_direction"));
        // The split scalar crosses the chunk boundary.
        assert_eq!(s.put_chunk(Endpoint::Agent, &PutChunk { transfer_id: id.clone(), chunk: Chunk::new(0, &text[..2]) }).unwrap(), 2);
        assert_eq!(s.sealed(Endpoint::Agent, &id).err().unwrap().0.details["next_offset"], 2);
        s.put_chunk(Endpoint::Agent, &PutChunk { transfer_id: id.clone(), chunk: Chunk::new(2, &text[2..]) }).unwrap();
        assert_eq!(s.put_seal(Endpoint::Agent, &id).unwrap(), artifact);
        let sealed = s.sealed(Endpoint::Agent, &id).unwrap();
        assert_eq!(sealed.binding(), &patch());
        s.close(Endpoint::Operator, &id);
        assert!(s.put_status(Endpoint::Agent, &id).is_ok(), "another role cannot close it");
        s.close(Endpoint::Agent, &id);
        s.close(Endpoint::Agent, &id);
        assert_eq!(op(Endpoint::Agent).unwrap_err(), "unknown_transfer");
        // The consuming operation still holds the bytes and the reservation.
        let mut read = vec![0; text.len()];
        sealed.file().read_exact_at(&mut read, 0).unwrap();
        assert_eq!(read, text);
        assert_eq!(s.usage(), (1, artifact.length));
        drop(sealed);
        assert_eq!(s.usage(), (0, 0));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0, "staging removed");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn failed_seals_discard_and_idle_handles_expire() {
        let (s, dir) = store(Budgets { storage: 16, in_flight: 2, idle: Duration::from_millis(50), ..Budgets::default() });
        let mut lie = Artifact::of(b"ab");
        lie.sha256 = digest(b"ac");
        let id = s.open_upload(Endpoint::Agent, patch(), lie, Kind::Text).unwrap();
        s.put_chunk(Endpoint::Agent, &PutChunk { transfer_id: id.clone(), chunk: Chunk::new(0, b"ab") }).unwrap();
        assert_eq!(s.put_seal(Endpoint::Agent, &id).unwrap_err().reason(), Some("digest"));
        assert_eq!(s.put_status(Endpoint::Agent, &id).unwrap_err().reason(), Some("unknown_transfer"));
        assert_eq!(s.usage(), (0, 0));

        let a = s.open_upload(Endpoint::Agent, patch(), Artifact::of(b""), Kind::Text).unwrap();
        let _b = s.open_upload(Endpoint::Agent, patch(), Artifact::of(b""), Kind::Text).unwrap();
        let e = s.open_upload(Endpoint::Agent, patch(), Artifact::of(b""), Kind::Text).unwrap_err();
        assert_eq!(e.0.details["resource"], "in_flight");
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(s.put_status(Endpoint::Agent, &a).unwrap_err().reason(), Some("unknown_transfer"));
        assert_eq!(s.usage(), (0, 0));

        let pinned = s.pin_file(5).unwrap();
        pinned.write_all_at(b"hello", 0).unwrap();
        let r = s.admit(5).unwrap();
        let d = s.open_download(Endpoint::Operator, Binding::Review { proposal_id: digest(b"p") }, r, pinned, Artifact::of(b"hello")).unwrap();
        let chunk = s.get_chunk(Endpoint::Operator, &GetChunk { transfer_id: d.clone(), offset: 1, length: 3 }).unwrap();
        assert_eq!(chunk.decode().unwrap(), b"ell");
        assert_eq!(s.get_chunk(Endpoint::Operator, &GetChunk { transfer_id: d.clone(), offset: 4, length: 2 }).unwrap_err().reason(), Some("range"));
        assert_eq!(s.put_seal(Endpoint::Operator, &d).unwrap_err().reason(), Some("wrong_direction"));
        assert_eq!(s.sealed(Endpoint::Operator, &d).err().unwrap().reason(), Some("wrong_direction"));
        fs::remove_dir_all(dir).unwrap();
    }
}
