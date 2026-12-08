//! Private, opt-in capture for a renderer whose exact published base was verified by the caller.
//!
//! `Capture::spawn` inherits both endpoints into exactly one host. The host must consume the
//! observation endpoint for the same raw window as the mailbox. Call `collect` while it ticks,
//! then `latest` and `snapshot` only with the current published base. No live state is read here.

pub mod semantic;

use std::collections::{BTreeMap, VecDeque};
use std::ffi::CString;
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::FileExt;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command};

use serde::Deserialize;
use serde_json::value::RawValue;

use zorn_cli::navigation_index::{Base, Refusal};
use zorn_cli::window_scene::{self, Binding, FrameId, FrameSource, Lookup, Presented, RawFrameEvidence, RawFrameView};

const HEADER: usize = 128;
const META: usize = 32768;
const PLANES: usize = 16 * 1024 * 1024;
const SIZE: usize = HEADER + META + PLANES;

/// Reflected values are retained as raw JSON, including each material's original spelling.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Metadata {
    pub names: [String; 10],
    pub objects: Vec<Object>,
    pub materials: Box<RawValue>,
    pub models: Vec<Model>,
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Object {
    pub id: u32,
    pub mesh: Box<RawValue>,
    pub material: Box<RawValue>,
    #[serde(rename = "override")]
    pub material_override: Box<RawValue>,
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Model {
    pub id: u32,
    pub name: String,
    pub material: Box<RawValue>,
}

/// Immutable data from a single confirmed submission; IDs are the original raster IDs.
#[derive(Clone)]
pub struct Snapshot {
    pub sequence: u64,
    pub size: [u32; 2],
    pub rgba: Vec<u8>,
    pub ids: Vec<u32>,
    pub metadata: Metadata,
}
struct Submission { base: Base, snapshot: Snapshot, bytes: usize }

/// The caller attests the renderer and supplies checked object lifetimes and typed owner bindings.
/// Supplying a binding is an assertion by the caller, not an inference made by this module.
pub struct Capture {
    mailbox: File,
    view: RawFrameView,
    attested: Option<Base>,
    last_sequence: u64,
    submissions: VecDeque<Submission>,
    presentations: VecDeque<(FrameId, u64)>,
    bytes: usize,
}

struct Lock(RawFd);
impl Lock {
    fn acquire(fd: RawFd) -> io::Result<Self> {
        let mut lock: libc::flock = unsafe { std::mem::zeroed() };
        lock.l_type = libc::F_RDLCK as _;
        lock.l_whence = libc::SEEK_SET as _;
        if unsafe { libc::fcntl(fd, libc::F_SETLK, &lock) } == -1 {
            Err(io::Error::last_os_error())
        } else { Ok(Self(fd)) }
    }
}
impl Drop for Lock {
    fn drop(&mut self) {
        let mut lock: libc::flock = unsafe { std::mem::zeroed() };
        lock.l_type = libc::F_UNLCK as _;
        lock.l_whence = libc::SEEK_SET as _;
        unsafe { libc::fcntl(self.0, libc::F_SETLK, &lock); }
    }
}
fn u32_at(b: &[u8], n: usize) -> u32 { u32::from_le_bytes(b[n..n + 4].try_into().unwrap()) }
fn u64_at(b: &[u8], n: usize) -> u64 { u64::from_le_bytes(b[n..n + 8].try_into().unwrap()) }
fn duplicate(fd: RawFd) -> io::Result<OwnedFd> {
    let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 10) };
    if copy < 0 { Err(io::Error::last_os_error()) }
    else { Ok(unsafe { OwnedFd::from_raw_fd(copy) }) }
}

impl Capture {
    /// Launch one host with private inherited descriptors. The host command must open the
    /// intended raw window first. Other processes must not inherit either endpoint.
    pub fn spawn(command: &mut Command) -> io::Result<(Self, Child)> {
        let name = CString::new("zorn-window-capture").unwrap();
        let raw = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING) };
        if raw < 0 { return Err(io::Error::last_os_error()); }
        let original = unsafe { OwnedFd::from_raw_fd(raw) };
        let mailbox = File::from(duplicate(original.as_raw_fd())?);
        drop(original);
        let fd = mailbox.as_raw_fd();
        mailbox.set_len(SIZE as u64)?;
        if unsafe { libc::fcntl(fd, libc::F_ADD_SEALS, libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_SEAL) } < 0 {
            return Err(io::Error::last_os_error());
        }
        let (view, original) = RawFrameView::channel()?;
        let provider = duplicate(original.as_raw_fd())?;
        drop(original);
        let observation = provider.as_raw_fd();
        command.env("ZORN_WINDOW_CAPTURE_FD", fd.to_string())
            .env("ZORN_WINDOW_OBSERVATION_FD", observation.to_string());
        unsafe {
            command.pre_exec(move || {
                for fd in [fd, observation] {
                    let flags = libc::fcntl(fd, libc::F_GETFD);
                    if flags < 0 || libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        let child = command.spawn()?;
        drop(provider);
        Ok((Self { mailbox, view, attested: None, last_sequence: 0, submissions: VecDeque::new(), presentations: VecDeque::new(), bytes: 0 }, child))
    }

    /// Explicitly attest a new full base after verifying its renderer and schema. Old
    /// observations are discarded; the same attestation must never be reused across hosts.
    pub fn reattest(&mut self, base: Base) {
        self.attested = Some(base);
        self.submissions.clear();
        self.presentations.clear();
        self.bytes = 0;
    }

    /// Consume the current mailbox slot without blocking. `bindings` must resolve each actual
    /// raster ID, including sky 0, to checked bindings or explicitly unattributed `None`.
    /// Return `None` from the closure to reject an ID. The outer `Option` distinguishes that
    /// rejection from an explicitly unattributed contribution.
    pub fn collect(&mut self, current: &Base, mut bindings: impl FnMut(u32, &Metadata) -> Option<Option<Vec<Binding>>>) -> bool {
        if !self.matches_base(current) { return false; }
        let Some((seq, size, rgba, ids, metadata, metadata_len)) = self.read_slot(current) else { return false };
        if seq <= self.last_sequence { return false; }
        self.last_sequence = seq;
        let mut by_id = BTreeMap::new();
        let mut compact = Vec::with_capacity(ids.len());
        let mut entries = Vec::new();
        for &id in &ids {
            let index = if let Some(index) = by_id.get(&id) { *index } else {
                if entries.len() >= 128 || !known_id(id, &metadata) { return false; }
                let Some(binding) = bindings(id, &metadata) else { return false };
                let index = entries.len() as u32 + 1;
                entries.push(binding);
                by_id.insert(id, index);
                index
            };
            compact.push(index);
        }
        let Ok(binding_bytes) = serde_json::to_vec(&entries) else { return false };
        if metadata_len.checked_add(binding_bytes.len()).map_or(true, |n| n > META) { return false; }
        let Some(evidence) = RawFrameEvidence::prepare(size, rgba.clone(), compact, entries, current) else { return false };
        if !self.view.record_accepted(seq, Some(evidence)) { return false; }
        let bytes = ids.len() * 12 + metadata_len + binding_bytes.len();
        while self.submissions.len() >= 8 || self.bytes + bytes > 64 * 1024 * 1024 {
            let Some(old) = self.submissions.pop_front() else { return false };
            self.bytes -= old.bytes;
        }
        self.bytes += bytes;
        self.submissions.push_back(Submission { base: current.clone(), snapshot: Snapshot { sequence: seq, size, rgba, ids, metadata }, bytes });
        true
    }

    fn read_slot(&self, current: &Base) -> Option<(u64, [u32; 2], Vec<u8>, Vec<u32>, Metadata, usize)> {
        let _lock = Lock::acquire(self.mailbox.as_raw_fd()).ok()?;
        let mut h = [0; HEADER];
        self.mailbox.read_exact_at(&mut h, 0).ok()?;
        if &h[..8] != b"ZRCAP001" || u32_at(&h, 8) != 2 || h[104..].iter().any(|b| *b != 0)
            || u64_at(&h, 32) != current.generation || &h[40..104] != current.ir_hash.as_bytes()
            || !current.ir_hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) { return None; }
        let size = [u32_at(&h, 12), u32_at(&h, 16)];
        let count = (size[0] as usize).checked_mul(size[1] as usize)?;
        let plane = count.checked_mul(4)?;
        let metadata_len = u32_at(&h, 20) as usize;
        let seq = u64_at(&h, 24);
        if size.contains(&0) || seq == 0 || metadata_len == 0 || metadata_len > META || plane.checked_mul(2)? > PLANES { return None; }
        let mut json = vec![0; metadata_len];
        self.mailbox.read_exact_at(&mut json, HEADER as u64).ok()?;
        let metadata: Metadata = serde_json::from_slice(&json).ok()?;
        if metadata.objects.len() != 9 || metadata.models.len() > 32 { return None; }
        for id in 1..=9 { if metadata.objects.iter().filter(|o| o.id == id).count() != 1 { return None; } }
        for model in &metadata.models {
            if !(1000..1032).contains(&model.id) || metadata.models.iter().filter(|m| m.id == model.id).count() != 1 { return None; }
        }
        let mut rgba = vec![0; plane];
        let mut raw_ids = vec![0; plane];
        self.mailbox.read_exact_at(&mut rgba, (HEADER + META) as u64).ok()?;
        self.mailbox.read_exact_at(&mut raw_ids, (HEADER + META + plane) as u64).ok()?;
        let ids = raw_ids.chunks_exact(4).map(|p| u32::from_le_bytes(p.try_into().unwrap())).collect();
        Some((seq, size, rgba, ids, metadata, metadata_len))
    }

    /// Discover the newest retained presentation with matching captured evidence.
    /// It may no longer be on screen; selections must identify an observed frame.
    pub fn latest(&mut self, current: &Base) -> Option<Presented> {
        if !self.matches_base(current) { return None; }
        let (newest, newest_seq) = self.view.latest_submission()?;
        for distance in 0..8 {
            let Some(present) = newest.frame.present.checked_sub(distance) else { break };
            if present == 0 { break; }
            let (presented, seq) = if distance == 0 {
                (newest.clone(), newest_seq)
            } else if let Some(submission) = self.view.submission(present) {
                submission
            } else {
                continue;
            };
            if !self.submissions.iter().any(|s| s.base == *current && s.snapshot.sequence == seq)
                || !matches!(self.view.lookup(&presented.frame, current), Lookup::Found(_)) {
                continue;
            }
            if !self.presentations.iter().any(|(frame, _)| *frame == presented.frame) {
                if self.presentations.len() == 8 { self.presentations.pop_front(); }
                self.presentations.push_back((presented.frame.clone(), seq));
            }
            return Some(presented);
        }
        None
    }

    /// Metadata is exposed only after rechecking the provider's exact sequence, digest,
    /// window, dimensions and base. Eviction or a lost channel returns `None`.
    pub fn snapshot(&mut self, frame: &FrameId, current: &Base) -> Option<&Snapshot> {
        if !self.matches_base(current) || !matches!(self.lookup(frame, current), Lookup::Found(_)) { return None; }
        let seq = self.presentations.iter().find(|(f, _)| f == frame)?.1;
        self.submissions.iter().find(|s| s.base == *current && s.snapshot.sequence == seq).map(|s| &s.snapshot)
    }

    /// Serve navigation queries only for confirmed, retained and explicitly attested frames.
    pub fn query(&mut self, request: &[u8], current: &Base, authorized: impl FnOnce(&str) -> bool) -> Result<serde_json::Value, Refusal> {
        self.matches_base(current);
        window_scene::query_source(self, request, current, authorized)
    }

    fn matches_base(&mut self, current: &Base) -> bool {
        if self.attested.as_ref() != Some(current) { self.attested = None; }
        self.attested.is_some()
    }
}

impl FrameSource for Capture {
    fn window_id(&self) -> &str { self.view.window_id() }
    fn lookup(&mut self, frame: &FrameId, base: &Base) -> Lookup {
        if !self.matches_base(base) || !self.presentations.iter().any(|(f, seq)|
            f == frame && self.submissions.iter().any(|s| s.base == *base && s.snapshot.sequence == *seq)) {
            return Lookup::Missed;
        }
        self.view.lookup(frame, base)
    }

    fn guard_sequence(&mut self, frame: &FrameId, base: &Base) -> Result<Option<u64>, ()> {
        self.snapshot(frame, base).map(|s| Some(s.sequence)).ok_or(())
    }
}

fn known_id(id: u32, metadata: &Metadata) -> bool {
    id <= 9 || (metadata.models.iter().filter(|m| m.id == id).count() == 1 && id >= 1000 && id < 1032)
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod native_tests;
