//! Optional trusted standalone object + stack-report cache (DESIGN.md §6/A90).
//! Direct-mapped slots bound storage even across crashes. Eviction replaces the directory
//! entry, never the inode a concurrent reader is validating.
use std::{collections::BTreeSet, fs::{self, File, OpenOptions}, io::{self, Read, Write},
    os::{fd::AsRawFd, unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt}}, path::{Path, PathBuf}, process::Command};
use sha2::{Digest, Sha256};
use crate::CompilerProfile;

const MAGIC: &[u8] = b"zorn-native/v1\0";
const MAX_ENTRY: u64 = 2 << 20; // 256 slots plus one locked publication temporary.
const SNAPSHOT_MAGIC: &[u8] = b"zorn-native-snapshot/v1\0";
type Key = [u8; 32];

pub(crate) fn command(cc: &Path) -> Command {
    let mut cmd = Command::new(cc);
    cmd.env_clear().env("PATH", "/usr/bin").env("LC_ALL", "C");
    cmd
}

/// The split profile uses a system driver with fixed search paths. Preserve custom
/// launchers, include paths, instrumentation and toolchain overrides on the ordinary path.
pub(crate) fn system_cc(profile: &CompilerProfile) -> Option<PathBuf> {
    let [cc] = profile.cc.as_slice() else { return None };
    if std::env::vars_os().any(|(k, _)| {
        let k = k.to_string_lossy();
        matches!(k.as_ref(), "CPATH" | "C_INCLUDE_PATH" | "LIBRARY_PATH" | "COMPILER_PATH" | "SDKROOT" | "SOURCE_DATE_EPOCH")
            || ["LD_", "GCC_", "CCC_", "CLANG_"].iter().any(|p| k.starts_with(p))
    }) { return None; }
    let selected = if Path::new(cc).components().count() > 1 { PathBuf::from(cc) } else {
        std::env::split_paths(&std::env::var_os("PATH")?).map(|dir| dir.join(cc)).find(|p| p.is_file())?
    };
    let driver = fs::canonicalize(selected).ok()?;
    (driver == fs::canonicalize(Path::new("/usr/bin").join(&profile.family)).ok()?).then_some(driver)
}

pub(crate) struct Cache { dir: PathBuf, profile: Key }

/// Reject redirectable ancestors, including a private directory below somebody else's
/// writable directory. A root-owned sticky temporary directory is safe for an owned child.
fn private_root(dir: &Path) -> bool {
    let uid = unsafe { libc::geteuid() };
    dir.ancestors().all(|p| fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()
        && (m.uid() == uid || m.uid() == 0) && (m.mode() & 0o022 == 0 || (m.uid() == 0 && m.mode() & 0o1000 != 0))))
        && fs::symlink_metadata(dir).is_ok_and(|m| m.uid() == uid && m.mode() & 0o077 == 0)
}

fn text(cmd: &mut Command) -> Option<String> {
    let out = cmd.output().ok()?;
    out.status.success().then(|| String::from_utf8(out.stdout).ok()).flatten()
}

fn field(h: &mut Sha256, bytes: &[u8]) { h.update((bytes.len() as u64).to_le_bytes()); h.update(bytes); }

/// Identify the actual back end and assembler selected by the driver, including their
/// dynamic library closures. Unknown specs, driver configurations or plugins stay cold.
fn tool_key(cc: &Path, flags: &[&str], dir: &Path, profile: &CompilerProfile) -> Option<Key> {
    if fs::metadata("/etc/ld.so.preload").is_ok_and(|m| m.len() != 0) { return None; }
    let mut tools = BTreeSet::from([cc.to_owned()]);
    let trace = command(cc).args(flags).args(["-###", "-c", "part.i", "-o", "part.o"]).current_dir(dir).output().ok()?;
    if !trace.status.success() { return None; }
    let trace = std::str::from_utf8(&trace.stderr).ok()?;
    if trace.contains("Reading specs from") || trace.contains("Configuration file:") || trace.contains("-fplugin") || trace.contains("\"-load\"") { return None; }
    let mut hash = Sha256::new();
    field(&mut hash, MAGIC);
    field(&mut hash, zorn_ir::TOOLCHAIN.as_bytes());
    field(&mut hash, profile.target.triple.as_bytes());
    field(&mut hash, profile.identity().as_bytes());
    for flag in flags { field(&mut hash, flag.as_bytes()); }
    let commands: Vec<_> = trace.lines().filter(|l| l.starts_with(' ') && l.trim() != "(in-process)").collect();
    let expected = if profile.family == "gcc" { 2 } else { 1 };
    if commands.len() != expected { return None; }
    for (i, line) in commands.iter().enumerate() {
        field(&mut hash, line.as_bytes());
        let name = Path::new(line.split_whitespace().next()?.trim_matches('"'));
        let path = if name.is_absolute() { name.to_owned() } else { Path::new("/usr/bin").join(name) };
        let exe = fs::canonicalize(path).ok()?;
        if profile.family == "clang" {
            if exe != cc || !line.contains("\"-cc1\"") { return None; }
        } else if (i == 0 && name.file_name()? != "cc1") || (i == 1 && name.file_name()? != "as") { return None; }
        tools.insert(exe);
    }
    let mut files = tools.clone();
    for tool in &tools {
        let deps = text(command(Path::new("/usr/bin/ldd")).arg(tool))?;
        for line in deps.lines().map(str::trim) {
            if line.starts_with("linux-vdso.so.") { continue; }
            let path = Path::new(line.split_once(" => ").map_or(line, |x| x.1).split_whitespace().next()?);
            if !path.is_absolute() { return None; }
            files.insert(fs::canonicalize(path).ok()?);
        }
    }
    for path in files {
        let mut f = File::open(&path).ok()?;
        if !path.starts_with("/usr") || !f.metadata().ok()?.is_file() { return None; }
        field(&mut hash, path.as_os_str().as_encoded_bytes());
        let mut digest = Sha256::new();
        io::copy(&mut f, &mut digest).ok()?;
        hash.update(digest.finalize());
    }
    Some(hash.finalize().into())
}

impl Cache {
    pub(crate) fn open(cc: &Path, flags: &[&str], scratch: &Path, profile: &CompilerProfile) -> Option<Self> {
        if std::env::var_os("ZORN_CACHE").is_some_and(|s| s == "off") { return None; }
        let base = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")).filter(|p| p.is_absolute()))?;
        let dir = base.join("zorn/native-fragments");
        fs::DirBuilder::new().mode(0o700).recursive(true).create(&dir).ok()?;
        if !private_root(&dir) { return None; }
        let path = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes()).ok()?;
        if unsafe { libc::faccessat(libc::AT_FDCWD, path.as_ptr(), libc::W_OK | libc::X_OK, libc::AT_EACCESS) } != 0 { return None; }
        Some(Self { dir, profile: tool_key(cc, flags, scratch, profile)? })
    }

    pub(crate) fn key(&self, preprocessed: &[u8]) -> Key {
        let mut hash = Sha256::new();
        hash.update(self.profile);
        hash.update(preprocessed);
        hash.finalize().into()
    }

    fn slot(&self, key: &Key) -> PathBuf { self.dir.join(format!("{:02x}.pack", key[0])) }

    pub(crate) fn restore(&self, key: &Key, obj: &Path, su: &Path) -> io::Result<bool> {
        let Ok(file) = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(self.slot(key)) else { return Ok(false) };
        let m = file.metadata()?;
        if !m.is_file() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o077 != 0 || m.len() > MAX_ENTRY { return Ok(false); }
        let mut bytes = Vec::with_capacity(m.len() as usize);
        file.take(MAX_ENTRY + 1).read_to_end(&mut bytes)?;
        let Some((object, report)) = unpack(&bytes, key) else { return Ok(false) };
        if let Err(e) = fs::write(obj, object).and_then(|_| fs::write(su, report)) {
            let _ = fs::remove_file(obj);
            let _ = fs::remove_file(su);
            return Err(e);
        }
        Ok(true)
    }

    /// Only called after final qualification and successful bundle publication. A failed
    /// write, cache clash or unavailable lock never affects the candidate.
    pub(crate) fn publish(&self, entries: &[(Key, PathBuf, PathBuf)]) -> io::Result<()> {
        let quota = std::env::var("ZORN_MANAGED_NATIVE_LIMIT").ok().and_then(|s| s.parse().ok());
        self.publish_bounded(entries, quota)
    }

    fn publish_bounded(&self, entries: &[(Key, PathBuf, PathBuf)], quota: Option<u64>) -> io::Result<()> {
        if entries.is_empty() { return Ok(()); }
        let lock = File::open(&self.dir)?;
        if lock.try_lock().is_err() { return Ok(()); }
        let tmp = self.dir.join(".pending");
        let _ = fs::remove_file(&tmp);
        let mut used = if quota.is_some() {
            fs::read_dir(&self.dir)?.filter_map(Result::ok).filter_map(|entry| entry.metadata().ok())
                .filter(|m| m.is_file()).fold(0u64, |sum, m| sum.saturating_add(m.len()))
        } else { 0 };
        for (key, obj, su) in entries {
            let len = obj.metadata()?.len();
            let size = len.saturating_add(su.metadata()?.len()).saturating_add((MAGIC.len() + 72) as u64);
            if size > MAX_ENTRY || quota.is_some_and(|max| used.saturating_add(size) > max) { continue; }
            let obj = fs::read(obj)?;
            let su = fs::read(su)?;
            let mut digest = Sha256::new();
            digest.update(key); digest.update(len.to_le_bytes()); digest.update(&obj); digest.update(&su);
            let slot = self.slot(key);
            let old = fs::metadata(&slot).map_or(0, |m| m.len());
            let written = (|| {
                let mut f = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
                for b in [MAGIC, key, &len.to_le_bytes(), &digest.finalize()[..], &obj, &su] { f.write_all(b)?; }
                drop(f);
                fs::rename(&tmp, &slot)
            })();
            if written.is_err() { let _ = fs::remove_file(&tmp); }
            written?;
            used = used.saturating_sub(old).saturating_add(size);
        }
        Ok(())
    }
}

fn unpack<'a>(bytes: &'a [u8], key: &Key) -> Option<(&'a [u8], &'a [u8])> {
    let body = bytes.strip_prefix(MAGIC)?.strip_prefix(key.as_slice())?;
    let (len, rest) = body.split_at_checked(8)?;
    let (digest, payload) = rest.split_at_checked(32)?;
    let mut h = Sha256::new(); h.update(key); h.update(len); h.update(payload);
    if h.finalize()[..] != *digest { return None; }
    payload.split_at_checked(usize::try_from(u64::from_le_bytes(len.try_into().ok()?)).ok()?)
}

fn packed_key(bytes: &[u8]) -> Option<Key> {
    let key: Key = bytes.strip_prefix(MAGIC)?.get(..32)?.try_into().ok()?;
    unpack(bytes, &key)?;
    Some(key)
}

fn managed_dir(root: &Path, create: bool) -> Option<File> {
    let open = |path: &Path| OpenOptions::new().read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC).open(path).ok();
    let private = |file: &File| file.metadata().is_ok_and(|m| m.is_dir()
        && m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o077 == 0);
    let root = open(root)?;
    if !private(&root) { return None; }
    let path = PathBuf::from(format!("/proc/self/fd/{}/native-fragments", root.as_raw_fd()));
    if create { let _ = fs::DirBuilder::new().mode(0o700).create(&path); }
    let dir = open(&path)?;
    private(&dir).then_some(dir)
}

fn anchored(dir: &File) -> PathBuf { PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd())) }

/// Copy records from a pinned, operator-owned private cache into a bounded job exchange.
pub fn snapshot(root: &Path, limit: u64) -> Option<Vec<u8>> {
    if limit < SNAPSHOT_MAGIC.len() as u64 { return None; }
    let handle = managed_dir(root, false)?;
    let dir = anchored(&handle);
    let mut result = SNAPSHOT_MAGIC.to_vec();
    for slot in 0..=u8::MAX {
        let path = dir.join(format!("{slot:02x}.pack"));
        let Ok(file) = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path) else { continue };
        let Ok(meta) = file.metadata() else { continue };
        if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0
            || meta.len() > MAX_ENTRY || (result.len() as u64).saturating_add(4).saturating_add(meta.len()) > limit { continue; }
        let mut bytes = Vec::new();
        if file.take(MAX_ENTRY + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 != meta.len()
            || packed_key(&bytes).is_none_or(|key| key[0] != slot) { continue; }
        result.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        result.extend_from_slice(&bytes);
    }
    (result.len() > SNAPSHOT_MAGIC.len()).then_some(result)
}

/// Install only complete, bounded records, replacing directory entries rather than open files.
pub fn restore_snapshot(root: &Path, bytes: &[u8], limit: u64) -> bool {
    if bytes.len() as u64 > limit { return false; }
    let Some(mut remaining) = bytes.strip_prefix(SNAPSHOT_MAGIC) else { return false };
    let mut entries = Vec::new();
    let mut seen = [false; 256];
    while !remaining.is_empty() {
        let Some((length, rest)) = remaining.split_at_checked(4) else { return false };
        let len = u32::from_le_bytes(length.try_into().expect("four bytes")) as usize;
        if len as u64 > MAX_ENTRY { return false; }
        let Some((record, rest)) = rest.split_at_checked(len) else { return false };
        let Some(key) = packed_key(record) else { return false };
        if std::mem::replace(&mut seen[key[0] as usize], true) { return false; }
        entries.push((key[0], record));
        remaining = rest;
    }
    if entries.is_empty() { return false; }
    let Some(lock) = managed_dir(root, true) else { return false };
    if lock.try_lock().is_err() { return false; }
    let dir = anchored(&lock);
    let temporary = dir.join(".pending");
    for (slot, record) in entries {
        let _ = fs::remove_file(&temporary);
        let written = OpenOptions::new().write(true).create_new(true).mode(0o600)
            .custom_flags(libc::O_NOFOLLOW).open(&temporary).and_then(|mut file| file.write_all(record));
        if written.is_err() || fs::rename(&temporary, dir.join(format!("{slot:02x}.pack"))).is_err() {
            let _ = fs::remove_file(&temporary);
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn damaged_report_or_colliding_profile_never_restores_an_object() {
        let dir = std::env::temp_dir().join(format!("zorn-native-pack-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let cache = Cache { dir: dir.clone(), profile: [1; 32] };
        let key = cache.key(b"body");
        let obj = dir.join("x.o"); let su = dir.join("x.su");
        fs::write(&obj, b"native").unwrap(); fs::write(&su, b"stack").unwrap();
        cache.publish(&[(key, obj.clone(), su.clone())]).unwrap();
        let packed = fs::read(cache.slot(&key)).unwrap();
        assert_eq!(unpack(&packed, &key), Some((&b"native"[..], &b"stack"[..])));
        let mut other = key; other[1] ^= 1;
        assert!(!cache.restore(&other, &obj, &su).unwrap());
        let mut bad = packed; *bad.last_mut().unwrap() ^= 1;
        assert!(unpack(&bad, &key).is_none());
        assert!(unpack(&bad[..bad.len()-1], &key).is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn bounded_snapshots_reject_damage_and_restore_complete_records() {
        let root = std::env::temp_dir().join(format!("zorn-native-snapshot-{}", std::process::id()));
        let source = root.join("source");
        let dir = source.join("native-fragments");
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).unwrap();
        let cache = Cache { dir, profile: [9; 32] };
        let key = cache.key(b"body");
        let obj = root.join("input.o");
        let su = root.join("input.su");
        fs::write(&obj, b"native").unwrap();
        fs::write(&su, b"stack").unwrap();
        cache.publish(&[(key, obj.clone(), su.clone())]).unwrap();

        let pack = snapshot(&source, 1 << 20).unwrap();
        let dest = root.join("dest");
        fs::DirBuilder::new().mode(0o700).create(&dest).unwrap();
        assert!(restore_snapshot(&dest, &pack, 1 << 20));
        let restored = Cache { dir: dest.join("native-fragments"), profile: [9; 32] };
        assert!(restored.restore(&key, &obj, &su).unwrap());
        assert_eq!(fs::read(&obj).unwrap(), b"native");
        assert_eq!(fs::read(&su).unwrap(), b"stack");
        let mut damaged = pack.clone();
        *damaged.last_mut().unwrap() ^= 1;
        assert!(!restore_snapshot(&dest, &damaged, 1 << 20));
        assert!(!restore_snapshot(&dest, &pack[..pack.len() - 1], 1 << 20));
        assert!(!restore_snapshot(&dest, &pack, pack.len() as u64 - 1));
        assert_eq!(snapshot(&dest, 1 << 20).unwrap(), pack);
        let redirected = root.join("redirected");
        symlink(&dest, &redirected).unwrap();
        assert!(snapshot(&redirected, 1 << 20).is_none());
        assert!(!restore_snapshot(&redirected, &pack, 1 << 20));
        let redirect_parent = root.join("redirect-parent");
        fs::DirBuilder::new().mode(0o700).create(&redirect_parent).unwrap();
        symlink(dest.join("native-fragments"), redirect_parent.join("native-fragments")).unwrap();
        assert!(snapshot(&redirect_parent, 1 << 20).is_none());
        assert!(!restore_snapshot(&redirect_parent, &pack, 1 << 20));
        fs::set_permissions(cache.slot(&key), fs::Permissions::from_mode(0o644)).unwrap();
        assert!(snapshot(&source, 1 << 20).is_none());
        fs::remove_file(cache.slot(&key)).unwrap();
        symlink(restored.slot(&key), cache.slot(&key)).unwrap();
        assert!(snapshot(&source, 1 << 20).is_none());
        fs::remove_file(cache.slot(&key)).unwrap();
        fs::write(cache.slot(&key), b"truncated").unwrap();
        fs::set_permissions(cache.slot(&key), fs::Permissions::from_mode(0o600)).unwrap();
        assert!(snapshot(&source, 1 << 20).is_none());
        let unwritable = root.join("not-a-directory");
        fs::write(&unwritable, b"file").unwrap();
        assert!(!restore_snapshot(&unwritable, &pack, 1 << 20));
        let quota_dir = root.join("quota");
        fs::DirBuilder::new().mode(0o700).create(&quota_dir).unwrap();
        let quota_cache = Cache { dir: quota_dir, profile: [9; 32] };
        quota_cache.publish_bounded(&[(key, obj.clone(), su.clone())], Some(1)).unwrap();
        assert!(!quota_cache.slot(&key).exists());
        quota_cache.publish_bounded(&[(key, obj.clone(), su.clone())], Some(1024)).unwrap();
        let used = fs::metadata(quota_cache.slot(&key)).unwrap().len();
        let mut another = key;
        another[0] ^= 1;
        quota_cache.publish_bounded(&[(another, obj, su)], Some(used)).unwrap();
        assert!(!quota_cache.slot(&another).exists());
        fs::remove_dir_all(root).unwrap();
    }
}
