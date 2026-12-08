//! The standalone compiler's private cache of verified bases (DESIGN.md §§5.6, 8.5.1, A90).
//!
//! One immutable pack per verified program, named by its `ir_hash`, holds the exact canonical
//! `ir.json`, the canonical source, the manifest, the expression slots and the unit certificates
//! recorded when this toolchain verified the program completely. It lets `verify`, `patch` and
//! `apply` skip fetching, decoding and re-verifying a live program they have verified before;
//! the live `ir_hash` is still read from the host for every operation, and the pack is used
//! only if it describes exactly that hash.
//!
//! The cache belongs to the user running the compiler: `$XDG_CACHE_HOME/zorn/verified-bases`
//! (or `~/.cache/…`), a `0700` directory owned by the effective user. No request, workspace or
//! wire input selects the path, and the managed build worker never opens it. Packs are written
//! to a private temporary file and published by atomic rename, so a reader sees a complete pack or
//! none and a published pack is never replaced. Readers check ownership, file type, permissions,
//! format, toolchain identity, the exact `ir_hash`, every section length and digest, and that the
//! IR bytes hash to the name, all from the bytes they read. Anything else (missing, corrupt,
//! foreign, unwritable) is ignored and the work is done afresh. `ZORN_CACHE=off` disables
//! reuse altogether, for cold qualification runs.
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::{ffi::OsStrExt, fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt}}},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use zorn_check::Certificates;
use zorn_ir::{Manifest, ProgramIr, TOOLCHAIN};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

const FORMAT: &str = "zorn-verified-base/1";
/// Packs kept; the oldest beyond this are evicted after each publication.
const KEEP: usize = 8;
const MAX_PACK: u64 = 1 << 30;

/// A verified program as the cache records it.
pub struct VerifiedBase {
    pub ir: ProgramIr,
    pub ir_hash: String,
    pub ir_json: Vec<u8>,
    pub source: String,
    pub manifest: Manifest,
    pub certificates: Option<Certificates>,
}

#[derive(Serialize, Deserialize)]
struct Facts {
    manifest: Manifest,
    slots: Vec<Option<String>>,
    certificates: Option<Certificates>,
}

#[derive(Serialize, Deserialize, PartialEq)]
struct Section {
    name: String,
    length: u64,
    sha256: String,
}

#[derive(Serialize, Deserialize)]
struct Header {
    format: String,
    toolchain: String,
    ir_hash: String,
    sections: Vec<Section>,
}

/// Whether the standalone CLI may reuse verified work at all.
pub fn enabled() -> bool {
    std::env::var_os("ZORN_CACHE").is_none_or(|v| v != "off")
}

#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
    root: Arc<File>,
}

fn hex(bytes: &[u8]) -> String { format!("{:x}", Sha256::digest(bytes)) }

pub(crate) fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    let cstr = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput));
    let (a, b) = (cstr(from)?, cstr(to)?);
    // SAFETY: valid NUL-terminated paths.
    let r = unsafe { libc::renameat2(libc::AT_FDCWD, a.as_ptr(), libc::AT_FDCWD, b.as_ptr(), libc::RENAME_NOREPLACE) };
    if r == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

fn euid() -> u32 { unsafe { libc::geteuid() } }

fn private_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && m.uid() == euid() && m.mode() & 0o077 == 0)
}

fn full_hash(hash: &str) -> bool { hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) }

impl Store {
    /// The user's cache, if reuse is enabled and the directory is usable.
    pub fn open() -> Option<Store> {
        if !enabled() { return None; }
        let base = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")).filter(|p| p.is_absolute()))?;
        Store::at(&base.join("zorn"))
    }

    /// A cache in `root` (created `0700`) with the same checks as the user's cache.
    pub fn at(root: &Path) -> Option<Store> {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(root).ok()?;
        let root = OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(root).ok()?;
        let meta = root.metadata().ok()?;
        if !meta.is_dir() || meta.uid() != euid() || meta.mode() & 0o077 != 0 { return None; }
        let dir = PathBuf::from(format!("/proc/self/fd/{}/verified-bases", root.as_raw_fd()));
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).ok()?;
        private_dir(&dir).then_some(Store { dir, root: Arc::new(root) })
    }

    /// Packs of different toolchains for the same program coexist.
    fn path(&self, ir_hash: &str) -> PathBuf { self.dir.join(format!("{ir_hash}-{}.pack", &TOOLCHAIN[..16])) }

    pub(crate) fn root_handle(&self) -> io::Result<File> { self.root.try_clone() }

    /// The verified base recorded for exactly `ir_hash`, or `None` to do the work afresh.
    pub fn load(&self, ir_hash: &str) -> Option<VerifiedBase> {
        if !full_hash(ir_hash) { return None; }
        let mut file = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(self.path(ir_hash)).ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() || meta.uid() != euid() || meta.mode() & 0o077 != 0 || meta.len() > MAX_PACK { return None; }
        let mut bytes = Vec::with_capacity(usize::try_from(meta.len()).ok()?);
        file.read_to_end(&mut bytes).ok()?;
        let base = decode(&bytes, ir_hash);
        // Publication is atomic, so a complete pack of ours that fails validation is corrupt:
        // remove it so that the next verification can publish a sound one.
        if base.is_none() { let _ = fs::remove_file(self.path(ir_hash)); }
        base
    }

    /// Read a validated pack only when it fits the caller's exchange budget.
    pub fn load_pack(&self, ir_hash: &str, limit: u64) -> Option<Vec<u8>> {
        if !full_hash(ir_hash) { return None; }
        let file = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(self.path(ir_hash)).ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() || meta.uid() != euid() || meta.mode() & 0o077 != 0 || meta.len() > MAX_PACK.min(limit) { return None; }
        let mut bytes = Vec::new();
        file.take(meta.len() + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 != meta.len() || unpack(&bytes, ir_hash).is_none() {
            let _ = fs::remove_file(self.path(ir_hash));
            return None;
        }
        Some(bytes)
    }

    /// Publish a validated worker result after the entire job has succeeded.
    pub fn publish_pack(&self, ir_hash: &str, bytes: &[u8]) {
        if !full_hash(ir_hash) || bytes.len() as u64 > MAX_PACK { return; }
        let target = self.path(ir_hash);
        if target.exists() || unpack(bytes, ir_hash).is_none() { return; }
        self.write_pack(&target, bytes);
    }

    /// Record a completely verified program. Failures only cost a later cold verification.
    pub fn publish(&self, ir_hash: &str, ir_json: &[u8], source: &str, manifest: &Manifest, slots: &[Option<String>],
        certificates: Option<&Certificates>)
    {
        if !full_hash(ir_hash) || hex(ir_json) != ir_hash { return; }
        let target = self.path(ir_hash);
        if target.exists() { return; }
        let Some(bytes) = encode(ir_hash, ir_json, source, manifest, slots, certificates) else { return };
        self.write_pack(&target, &bytes);
    }

    fn write_pack(&self, target: &Path, bytes: &[u8]) {
        let nanos = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let temporary = self.dir.join(format!(".tmp-{}-{nanos}", std::process::id()));
        let written = OpenOptions::new().write(true).create_new(true).mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(&temporary)
            .and_then(|mut f| { f.write_all(bytes)?; f.set_permissions(fs::Permissions::from_mode(0o600)) });
        if written.is_ok() { let _ = rename_noreplace(&temporary, target); }
        let _ = fs::remove_file(&temporary);
        self.evict();
    }

    fn evict(&self) {
        let Ok(entries) = fs::read_dir(&self.dir) else { return };
        let now = SystemTime::now();
        let mut packs = Vec::new();
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(".tmp-") {
                // A temporary file left by an interrupted publisher.
                if now.duration_since(modified).unwrap_or_default() > Duration::from_secs(3600) { let _ = fs::remove_file(entry.path()); }
            } else if name.ends_with(".pack") {
                packs.push((modified, entry.path()));
            }
        }
        if packs.len() > KEEP {
            packs.sort();
            for (_, path) in &packs[..packs.len() - KEEP] { let _ = fs::remove_file(path); }
        }
    }
}

/// Encode a verified result for the private job channel.
pub fn encode_pack(ir_hash: &str, ir_json: &[u8], source: &str, manifest: &Manifest, slots: &[Option<String>],
    certificates: Option<&Certificates>) -> Option<Vec<u8>>
{
    if !full_hash(ir_hash) || hex(ir_json) != ir_hash { return None; }
    let bytes = encode(ir_hash, ir_json, source, manifest, slots, certificates)?;
    (bytes.len() as u64 <= MAX_PACK).then_some(bytes)
}

/// Validate a pack received from the private job channel.
pub fn decode_pack(bytes: &[u8], ir_hash: &str) -> Option<VerifiedBase> {
    if !full_hash(ir_hash) || bytes.len() as u64 > MAX_PACK { return None; }
    decode(bytes, ir_hash)
}

fn encode(ir_hash: &str, ir_json: &[u8], source: &str, manifest: &Manifest, slots: &[Option<String>],
    certificates: Option<&Certificates>) -> Option<Vec<u8>>
{
    let facts = serde_json::to_vec(&json!({"manifest": manifest, "slots": slots, "certificates": certificates})).ok()?;
    let sections: [(&str, &[u8]); 3] = [("ir.json", ir_json), ("source.zorn", source.as_bytes()), ("facts.json", &facts)];
    let header = Header { format: FORMAT.into(), toolchain: TOOLCHAIN.into(), ir_hash: ir_hash.into(),
        sections: sections.iter().map(|(name, bytes)| Section { name: (*name).into(), length: bytes.len() as u64, sha256: hex(bytes) }).collect() };
    let header = serde_json::to_vec(&header).ok()?;
    let mut out = format!("{FORMAT}\n{}\n", header.len()).into_bytes();
    out.extend_from_slice(&header);
    for (_, bytes) in sections { out.extend_from_slice(bytes); }
    Some(out)
}

fn unpack<'a>(bytes: &'a [u8], ir_hash: &str) -> Option<([&'a [u8]; 3], Facts)> {
    let rest = bytes.strip_prefix(format!("{FORMAT}\n").as_bytes())?;
    let newline = rest.iter().position(|&b| b == b'\n')?;
    let length: usize = std::str::from_utf8(&rest[..newline]).ok()?.parse().ok()?;
    let rest = &rest[newline + 1..];
    let header: Header = serde_json::from_slice(rest.get(..length)?).ok()?;
    if header.format != FORMAT || header.toolchain != TOOLCHAIN || header.ir_hash != ir_hash { return None; }
    let names: Vec<_> = header.sections.iter().map(|s| s.name.as_str()).collect();
    if names != ["ir.json", "source.zorn", "facts.json"] { return None; }
    let mut body = &rest[length..];
    let mut parts = [&[][..]; 3];
    for (part, section) in parts.iter_mut().zip(&header.sections) {
        let n = usize::try_from(section.length).ok()?;
        *part = body.get(..n)?;
        if hex(part) != section.sha256 { return None; }
        body = &body[n..];
    }
    if !body.is_empty() || hex(parts[0]) != ir_hash { return None; }
    std::str::from_utf8(parts[1]).ok()?;
    let facts: Facts = serde_json::from_slice(parts[2]).ok()?;
    if facts.manifest.ir_hash != ir_hash { return None; }
    Some((parts, facts))
}

fn decode(bytes: &[u8], ir_hash: &str) -> Option<VerifiedBase> {
    let (parts, facts) = unpack(bytes, ir_hash)?;
    let source = std::str::from_utf8(parts[1]).ok()?.to_string();
    let ir = zorn_ir::rebuild(&source, facts.slots).ok()?;
    Some(VerifiedBase { ir, ir_hash: ir_hash.into(), ir_json: parts[0].to_vec(), source, manifest: facts.manifest,
        certificates: facts.certificates })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROGRAM: &str = "struct S { n: i64 }\ncell c { state: S; caps: []; invariant: state.n >= 0; }\n\
        fn c.init() -> S { return S { n: 0 }; }\nfn c.step(inout s: S, _dt: f64) -> void { s.n = s.n + 1; }\n";

    fn verified() -> (ProgramIr, zorn_ir::FinalIr, Certificates) {
        let (ast, _) = zorn_syntax::parse_program(PROGRAM, "t.zorn");
        let (mut ir, _) = zorn_ir::lower(ast.unwrap());
        let (diagnostics, certificates, _) = zorn_check::check_program_reusing(&mut ir, zorn_check::Platform::base(),
            &zorn_check::Options::default(), None);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        let fin = zorn_ir::finalize(&ir, None).unwrap();
        (zorn_ir::parse(&fin.ir_json).unwrap(), fin, certificates)
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("zorn-reuse-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        dir
    }

    #[test]
    fn packs_round_trip_and_reject_anything_else() {
        let dir = scratch("pack");
        let store = Store::at(&dir.join("cache")).unwrap();
        let (ir, fin, certificates) = verified();
        assert!(store.load(&fin.ir_hash).is_none());
        store.publish(&fin.ir_hash, &fin.ir_json, &fin.source, &fin.manifest, &ir.expression_types, Some(&certificates));
        let pack = store.path(&fin.ir_hash);
        assert_eq!(fs::metadata(&pack).unwrap().mode() & 0o777, 0o600);
        let loaded = store.load(&fin.ir_hash).unwrap();
        assert!(loaded.ir == ir && loaded.ir_json == fin.ir_json && loaded.source == fin.source && loaded.manifest == fin.manifest);
        assert_eq!(loaded.certificates.as_ref(), Some(&certificates));
        // Another hash, a malformed hash, and IR bytes that do not hash to the name.
        assert!(store.load(&"0".repeat(64)).is_none());
        assert!(store.load("../x").is_none());
        let other = "1".repeat(64);
        store.publish(&other, &fin.ir_json, &fin.source, &fin.manifest, &ir.expression_types, None);
        assert!(!store.path(&other).exists());
        // A published pack is never replaced.
        let before = fs::read(&pack).unwrap();
        let received = Store::at(&dir.join("received")).unwrap();
        let mut damaged = before.clone();
        *damaged.last_mut().unwrap() ^= 1;
        received.publish_pack(&fin.ir_hash, &damaged);
        assert!(received.load(&fin.ir_hash).is_none());
        received.publish_pack(&fin.ir_hash, &before);
        assert_eq!(received.load_pack(&fin.ir_hash, before.len() as u64).as_deref(), Some(before.as_slice()));
        assert_eq!(received.load(&fin.ir_hash).unwrap().certificates.as_ref(), Some(&certificates));
        store.publish(&fin.ir_hash, &fin.ir_json, &fin.source, &fin.manifest, &ir.expression_types, None);
        assert_eq!(fs::read(&pack).unwrap(), before);
        // Any changed byte is detected and the pack is removed.
        for at in [10, before.len() / 2, before.len() - 1] {
            let mut bytes = before.clone();
            bytes[at] ^= 1;
            let _ = fs::remove_file(&pack);
            fs::write(&pack, &bytes).unwrap();
            fs::set_permissions(&pack, fs::Permissions::from_mode(0o600)).unwrap();
            assert!(store.load(&fin.ir_hash).is_none(), "flipped byte {at}");
            assert!(!pack.exists());
        }
        // Truncation, permissions and links.
        fs::write(&pack, &before[..before.len() - 7]).unwrap();
        fs::set_permissions(&pack, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(store.load(&fin.ir_hash).is_none());
        fs::write(&pack, &before).unwrap();
        fs::set_permissions(&pack, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(store.load(&fin.ir_hash).is_none(), "group or world access");
        let elsewhere = dir.join("elsewhere.pack");
        fs::write(&elsewhere, &before).unwrap();
        fs::set_permissions(&elsewhere, fs::Permissions::from_mode(0o600)).unwrap();
        let _ = fs::remove_file(&pack);
        std::os::unix::fs::symlink(&elsewhere, &pack).unwrap();
        assert!(store.load(&fin.ir_hash).is_none(), "symbolic link");
        // A pack of another toolchain is not this toolchain's evidence.
        let _ = fs::remove_file(&pack);
        let foreign = String::from_utf8(before.clone()).unwrap().replacen(TOOLCHAIN, &"f".repeat(64), 1);
        assert!(decode(foreign.as_bytes(), &fin.ir_hash).is_none());
        assert!(decode(&before, &fin.ir_hash).is_some());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_shared_or_foreign_directory_is_not_used() {
        let dir = scratch("dir");
        let shared = dir.join("shared");
        fs::DirBuilder::new().mode(0o755).create(&shared).unwrap();
        assert!(Store::at(&shared).is_none());
        let target = dir.join("target");
        fs::DirBuilder::new().mode(0o700).create(&target).unwrap();
        std::os::unix::fs::symlink(&target, dir.join("link")).unwrap();
        assert!(Store::at(&dir.join("link")).is_none());
        assert!(Store::at(&dir.join("private")).is_some());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn renamed_cache_root_cannot_redirect_publication() {
        let dir = scratch("pinned");
        let original = dir.join("cache");
        let moved = dir.join("moved");
        let target = dir.join("target");
        let store = Store::at(&original).unwrap();
        fs::DirBuilder::new().mode(0o700).create(&target).unwrap();
        fs::rename(&original, &moved).unwrap();
        std::os::unix::fs::symlink(&target, &original).unwrap();
        let (ir, fin, certificates) = verified();
        store.publish(&fin.ir_hash, &fin.ir_json, &fin.source, &fin.manifest, &ir.expression_types, Some(&certificates));
        assert!(store.load(&fin.ir_hash).is_some());
        assert!(moved.join("verified-bases").join(format!("{}-{}.pack", fin.ir_hash, &TOOLCHAIN[..16])).is_file());
        assert!(!target.join("verified-bases").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn eviction_keeps_the_newest_packs() {
        let dir = scratch("evict");
        let store = Store::at(&dir.join("cache")).unwrap();
        for i in 0..KEEP + 3 {
            let path = store.dir.join(format!("{i:064}-x.pack"));
            fs::write(&path, b"x").unwrap();
            let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000 + i as u64);
            fs::File::options().write(true).open(&path).unwrap().set_modified(time).unwrap();
        }
        store.evict();
        let mut left: Vec<_> = fs::read_dir(&store.dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left.len(), KEEP);
        assert_eq!(left[0], format!("{:064}-x.pack", 3));
        fs::remove_dir_all(&dir).unwrap();
    }
}
