//! Optional trusted standalone object + stack-report cache (DESIGN.md §6/A90).
//! Direct-mapped slots bound storage even across crashes. Eviction replaces the directory
//! entry, never the inode a concurrent reader is validating.
use std::{
    collections::BTreeSet,
    ffi::{CString, OsStr},
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd, IntoRawFd, RawFd},
        unix::{
            ffi::OsStrExt,
            fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
        },
    },
    path::{Component, Path, PathBuf},
    process::Command,
};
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

pub(crate) struct Cache { dir: File, profile: Key }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct UidRange {
    inner: u64,
    outer: u64,
    len: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NamespacePolicy {
    euid: u32,
    /// True when UID 0 in this namespace represents the host or namespace root.
    trust_uid0: bool,
    /// Kernel overflow UID when it is unmapped in this user namespace and host root is not
    /// mapped here; allowed only for leading non-writable system prefixes and standard
    /// root-owned sticky temp directories (`/tmp`, `/var/tmp`).
    unmapped_overflow: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EntryMeta {
    is_dir: bool,
    uid: u32,
    mode: u32,
    dev: u64,
}

impl From<&fs::Metadata> for EntryMeta {
    fn from(m: &fs::Metadata) -> Self {
        Self { is_dir: m.is_dir(), uid: m.uid(), mode: m.mode(), dev: m.dev() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WalkState {
    /// Leading host/namespace root or unmapped-host-root non-writable directories.
    SystemPrefix,
    /// Leading synthetic `euid`-owned root mount (e.g. a private tmpfs `/`) before
    /// crossing onto another mount such as a host bind-mounted `/home` or `/tmp`.
    SyntheticRoot { root_dev: u64 },
    /// Immediately below an unmapped-host-root sticky temp directory (`/tmp` or `/var/tmp`):
    /// the immediate child must be owned by `euid`, rejecting subdirectories of unmapped users.
    AfterUnmappedSticky,
    /// Inside an `euid`-owned directory: every remaining component must be owned by `euid`
    /// and non-writable by group or others.
    Owned,
}

fn euid() -> u32 {
    // SAFETY: `geteuid` has no preconditions and never fails.
    unsafe { libc::geteuid() }
}

fn parse_uid_map(text: &str) -> Option<Vec<UidRange>> {
    let mut ranges = Vec::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(inner) = parts.next() else { continue };
        let (Some(outer), Some(len), None) = (parts.next(), parts.next(), parts.next()) else { return None };
        ranges.push(UidRange {
            inner: inner.parse::<u32>().ok()? as u64,
            outer: outer.parse::<u32>().ok()? as u64,
            len: len.parse::<u32>().ok()? as u64,
        });
    }
    (!ranges.is_empty()).then_some(ranges)
}

fn read_uid_map() -> Option<Vec<UidRange>> {
    parse_uid_map(&fs::read_to_string("/proc/self/uid_map").ok()?)
}

fn read_overflow_uid() -> Option<u32> {
    fs::read_to_string("/proc/sys/kernel/overflowuid").ok()?.trim().parse().ok()
}

impl NamespacePolicy {
    fn from_parts(euid: u32, root_uid: u32, uid_map: Option<&[UidRange]>, overflow_uid: Option<u32>) -> Self {
        let Some(ranges) = uid_map else {
            return Self { euid, trust_uid0: root_uid == 0, unmapped_overflow: None };
        };
        let maps_inner = |id: u32| ranges.iter().any(|r| (id as u64) >= r.inner && (id as u64) < r.inner + r.len);
        let maps_outer = |id: u32| ranges.iter().any(|r| (id as u64) >= r.outer && (id as u64) < r.outer + r.len);
        let maps_zero_to_zero = ranges.iter().any(|r| r.inner == 0 && r.outer == 0 && r.len > 0);
        let trust_uid0 = root_uid == 0 || (maps_zero_to_zero && root_uid == euid);
        let unmapped_overflow = overflow_uid.filter(|&ov| !maps_inner(ov) && (!maps_outer(0) || root_uid == ov));
        Self { euid, trust_uid0, unmapped_overflow }
    }

    fn current(root_uid: u32) -> Self {
        let map = read_uid_map();
        Self::from_parts(euid(), root_uid, map.as_deref(), read_overflow_uid())
    }
}

fn step_ancestor(policy: NamespacePolicy, state: WalkState, path: &Path, meta: EntryMeta, is_root: bool) -> Option<WalkState> {
    if !meta.is_dir { return None; }
    let writable = meta.mode & 0o022 != 0;
    let sticky = meta.mode & 0o1000 != 0;
    let is_euid = meta.uid == policy.euid;
    let is_trusted_root = meta.uid == 0 && policy.trust_uid0;
    let is_unmapped_overflow = policy.unmapped_overflow == Some(meta.uid);
    let is_system_sticky_path = path == Path::new("/tmp") || path == Path::new("/var/tmp");

    if is_root {
        if writable { return None; }
        if is_euid {
            return Some(if policy.unmapped_overflow.is_some() {
                WalkState::SyntheticRoot { root_dev: meta.dev }
            } else {
                WalkState::Owned
            });
        }
        return (is_trusted_root || is_unmapped_overflow).then_some(WalkState::SystemPrefix);
    }

    match state {
        WalkState::SystemPrefix => {
            if is_euid {
                (!writable).then_some(WalkState::Owned)
            } else if is_trusted_root {
                (!writable || sticky).then_some(WalkState::SystemPrefix)
            } else if is_unmapped_overflow {
                if !writable {
                    Some(WalkState::SystemPrefix)
                } else if sticky && is_system_sticky_path {
                    Some(WalkState::AfterUnmappedSticky)
                } else {
                    None
                }
            } else {
                None
            }
        }
        WalkState::SyntheticRoot { root_dev } => {
            if is_euid {
                if writable { return None; }
                Some(if meta.dev == root_dev { WalkState::SyntheticRoot { root_dev } } else { WalkState::Owned })
            } else if is_trusted_root {
                (!writable || sticky).then_some(WalkState::SystemPrefix)
            } else if is_unmapped_overflow && meta.dev != root_dev {
                if !writable {
                    Some(WalkState::SystemPrefix)
                } else if sticky && is_system_sticky_path {
                    Some(WalkState::AfterUnmappedSticky)
                } else {
                    None
                }
            } else {
                None
            }
        }
        WalkState::AfterUnmappedSticky | WalkState::Owned => {
            (is_euid && !writable).then_some(WalkState::Owned)
        }
    }
}

fn openat_raw(dir_fd: RawFd, name: &OsStr, flags: libc::c_int, mode: libc::mode_t) -> io::Result<File> {
    let cname = CString::new(name.as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: `cname` is a valid NUL-terminated path and `dir_fd` is either `AT_FDCWD` or a live fd.
    let fd = unsafe { libc::openat(dir_fd, cname.as_ptr(), flags, mode as libc::c_uint) };
    if fd < 0 { return Err(io::Error::last_os_error()); }
    // SAFETY: `fd` is a newly opened descriptor owned exclusively by the returned `File`.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn mkdirat_dir(dir: &File, name: &OsStr, mode: libc::mode_t) -> io::Result<()> {
    let cname = CString::new(name.as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: `dir` is a live directory descriptor and `cname` is NUL-terminated.
    if unsafe { libc::mkdirat(dir.as_raw_fd(), cname.as_ptr(), mode) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn unlinkat_file(dir: &File, name: &str) -> io::Result<()> {
    let cname = CString::new(name).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: `dir` is a live directory descriptor and `cname` is NUL-terminated.
    if unsafe { libc::unlinkat(dir.as_raw_fd(), cname.as_ptr(), 0) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn renameat_entry(dir: &File, from: &str, to: &str) -> io::Result<()> {
    let from = CString::new(from).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let to = CString::new(to).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: `dir` is a live directory descriptor and both paths are NUL-terminated.
    if unsafe { libc::renameat(dir.as_raw_fd(), from.as_ptr(), dir.as_raw_fd(), to.as_ptr()) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn fstatat_len(dir: &File, name: &str) -> u64 {
    let Ok(cname) = CString::new(name) else { return 0 };
    let mut st = std::mem::MaybeUninit::<libc::stat>::zeroed();
    // SAFETY: `dir` is a live directory descriptor, `cname` is NUL-terminated, and `st` is valid storage.
    if unsafe { libc::fstatat(dir.as_raw_fd(), cname.as_ptr(), st.as_mut_ptr(), libc::AT_SYMLINK_NOFOLLOW) } == 0 {
        // SAFETY: `fstatat` succeeded and initialized `st`.
        let st = unsafe { st.assume_init() };
        if (st.st_mode & libc::S_IFMT) == libc::S_IFREG && st.st_size > 0 {
            return st.st_size as u64;
        }
    }
    0
}

fn dir_accessible(dir: &File) -> bool {
    // SAFETY: `dir` is a live directory descriptor and `"."` is a valid C string.
    unsafe { libc::faccessat(dir.as_raw_fd(), c".".as_ptr(), libc::W_OK | libc::X_OK, libc::AT_EACCESS) == 0 }
}

fn dir_used_bytes(dir: &File) -> io::Result<u64> {
    let clone = openat_raw(dir.as_raw_fd(), OsStr::new("."), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC, 0)?;
    let raw = clone.into_raw_fd();
    // SAFETY: `raw` is a live directory descriptor transferred to `fdopendir`.
    let stream = unsafe { libc::fdopendir(raw) };
    if stream.is_null() {
        let err = io::Error::last_os_error();
        // SAFETY: `fdopendir` failed, so `raw` is still owned here and must be closed.
        unsafe { libc::close(raw); }
        return Err(err);
    }
    struct DirGuard(*mut libc::DIR);
    impl Drop for DirGuard {
        fn drop(&mut self) {
            // SAFETY: `self.0` is a live directory stream from `fdopendir`.
            unsafe { libc::closedir(self.0); }
        }
    }
    let guard = DirGuard(stream);
    let mut sum = 0u64;
    loop {
        // SAFETY: `guard.0` is a live directory stream exclusively accessed in this loop.
        let entry = unsafe { libc::readdir(guard.0) };
        if entry.is_null() { break; }
        // SAFETY: `entry` is non-null and its `d_name` is NUL-terminated.
        let name = unsafe { (*entry).d_name.as_ptr() };
        let mut st = std::mem::MaybeUninit::<libc::stat>::zeroed();
        // SAFETY: `dir` is live, `name` is NUL-terminated, and `st` is valid storage.
        if unsafe { libc::fstatat(dir.as_raw_fd(), name, st.as_mut_ptr(), libc::AT_SYMLINK_NOFOLLOW) } == 0 {
            // SAFETY: `fstatat` succeeded and initialized `st`.
            let st = unsafe { st.assume_init() };
            if (st.st_mode & libc::S_IFMT) == libc::S_IFREG && st.st_size > 0 {
                sum = sum.saturating_add(st.st_size as u64);
            }
        }
    }
    Ok(sum)
}

/// Walk component-by-component from `/` without following symlinks, creating missing directories
/// only beneath already-validated ancestors, and return a pinned descriptor for `native-fragments`.
fn open_private_cache(base: &Path) -> Option<File> {
    if !base.is_absolute() { return None; }
    let full = base.join("zorn/native-fragments");
    let mut comps = full.components();
    if comps.next() != Some(Component::RootDir) { return None; }
    let mut segments = Vec::new();
    for comp in comps {
        match comp {
            Component::Normal(seg) => segments.push(seg),
            Component::CurDir => {}
            _ => return None,
        }
    }
    if segments.len() < 2 { return None; }

    let mut cur = openat_raw(libc::AT_FDCWD, OsStr::new("/"),
        libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0).ok()?;
    let root_meta = EntryMeta::from(&cur.metadata().ok()?);
    let policy = NamespacePolicy::current(root_meta.uid);
    let mut state = step_ancestor(policy, WalkState::SystemPrefix, Path::new("/"), root_meta, true)?;
    let mut path = PathBuf::from("/");

    for (i, seg) in segments.iter().enumerate() {
        path.push(seg);
        let is_zorn = i + 2 == segments.len();
        let is_leaf = i + 1 == segments.len();
        let flags = if is_leaf { libc::O_RDONLY } else { libc::O_PATH }
            | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        let next = match openat_raw(cur.as_raw_fd(), seg, flags, 0) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                match mkdirat_dir(&cur, seg, 0o700) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(_) => return None,
                }
                openat_raw(cur.as_raw_fd(), seg, flags, 0).ok()?
            }
            Err(_) => return None,
        };
        let meta = EntryMeta::from(&next.metadata().ok()?);
        state = step_ancestor(policy, state, &path, meta, false)?;
        if is_zorn && (meta.uid != policy.euid || meta.mode & 0o022 != 0) { return None; }
        if is_leaf && (meta.uid != policy.euid || meta.mode & 0o077 != 0 || meta.mode & 0o700 != 0o700 || !dir_accessible(&next)) {
            return None;
        }
        cur = next;
    }
    Some(cur)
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
        let dir = open_private_cache(&base)?;
        Some(Self { dir, profile: tool_key(cc, flags, scratch, profile)? })
    }

    pub(crate) fn key(&self, preprocessed: &[u8]) -> Key {
        let mut hash = Sha256::new();
        hash.update(self.profile);
        hash.update(preprocessed);
        hash.finalize().into()
    }

    fn slot_name(key: &Key) -> String { format!("{:02x}.pack", key[0]) }

    pub(crate) fn restore(&self, key: &Key, obj: &Path, su: &Path) -> io::Result<bool> {
        let slot = Self::slot_name(key);
        let Ok(file) = openat_raw(self.dir.as_raw_fd(), OsStr::new(&slot),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC, 0) else { return Ok(false) };
        let m = file.metadata()?;
        if !m.is_file() || m.uid() != euid() || m.mode() & 0o077 != 0 || m.len() > MAX_ENTRY { return Ok(false); }
        let mut bytes = Vec::with_capacity(m.len() as usize);
        file.take(MAX_ENTRY + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_ENTRY { return Ok(false); }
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
        let lock = openat_raw(self.dir.as_raw_fd(), OsStr::new("."),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC, 0)?;
        if lock.try_lock().is_err() { return Ok(()); }
        let _ = unlinkat_file(&self.dir, ".pending");
        let mut used = if quota.is_some() { dir_used_bytes(&self.dir)? } else { 0 };
        for (key, obj, su) in entries {
            let len = obj.metadata()?.len();
            let size = len.saturating_add(su.metadata()?.len()).saturating_add((MAGIC.len() + 72) as u64);
            if size > MAX_ENTRY || quota.is_some_and(|max| used.saturating_add(size) > max) { continue; }
            let obj = fs::read(obj)?;
            let su = fs::read(su)?;
            let mut digest = Sha256::new();
            digest.update(key); digest.update(len.to_le_bytes()); digest.update(&obj); digest.update(&su);
            let slot = Self::slot_name(key);
            let old = fstatat_len(&self.dir, &slot);
            let written = (|| -> io::Result<()> {
                let mut f = openat_raw(self.dir.as_raw_fd(), OsStr::new(".pending"),
                    libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0o600)?;
                for b in [MAGIC, key, &len.to_le_bytes(), &digest.finalize()[..], &obj, &su] { f.write_all(b)?; }
                drop(f);
                renameat_entry(&self.dir, ".pending", &slot)
            })();
            if written.is_err() { let _ = unlinkat_file(&self.dir, ".pending"); }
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
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "zorn-native-{tag}-{}-{}",
            std::process::id(),
            TEST_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        dir
    }

    fn open_cache_dir(dir: &Path, profile: Key) -> Cache {
        let handle = OpenOptions::new().read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(dir).unwrap();
        Cache { dir: handle, profile }
    }

    fn slot_path(dir: &Path, key: &Key) -> PathBuf { dir.join(Cache::slot_name(key)) }

    fn validate_chain(policy: NamespacePolicy, chain: &[(&str, EntryMeta)]) -> bool {
        let Some((&(root_path, root_meta), rest)) = chain.split_first() else { return false };
        if root_path != "/" || rest.len() < 2 { return false; }
        let Some(mut state) = step_ancestor(policy, WalkState::SystemPrefix, Path::new("/"), root_meta, true) else {
            return false;
        };
        for (i, &(path, meta)) in rest.iter().enumerate() {
            let Some(next) = step_ancestor(policy, state, Path::new(path), meta, false) else { return false };
            let is_zorn = i + 2 == rest.len();
            let is_leaf = i + 1 == rest.len();
            if is_zorn && (meta.uid != policy.euid || meta.mode & 0o022 != 0) { return false; }
            if is_leaf && (meta.uid != policy.euid || meta.mode & 0o077 != 0 || meta.mode & 0o700 != 0o700) {
                return false;
            }
            state = next;
        }
        true
    }

    #[test]
    fn damaged_report_or_colliding_profile_never_restores_an_object() {
        let dir = temp_root("pack");
        let cache = open_cache_dir(&dir, [1; 32]);
        let key = cache.key(b"body");
        let obj = dir.join("x.o"); let su = dir.join("x.su");
        fs::write(&obj, b"native").unwrap(); fs::write(&su, b"stack").unwrap();
        cache.publish(&[(key, obj.clone(), su.clone())]).unwrap();
        let packed = fs::read(slot_path(&dir, &key)).unwrap();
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
        let root = temp_root("snapshot");
        let source = root.join("source");
        let dir = source.join("native-fragments");
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).unwrap();
        let cache = open_cache_dir(&dir, [9; 32]);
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
        let restored_dir = dest.join("native-fragments");
        let restored = open_cache_dir(&restored_dir, [9; 32]);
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
        fs::set_permissions(slot_path(&dir, &key), fs::Permissions::from_mode(0o644)).unwrap();
        assert!(snapshot(&source, 1 << 20).is_none());
        fs::remove_file(slot_path(&dir, &key)).unwrap();
        symlink(slot_path(&restored_dir, &key), slot_path(&dir, &key)).unwrap();
        assert!(snapshot(&source, 1 << 20).is_none());
        fs::remove_file(slot_path(&dir, &key)).unwrap();
        fs::write(slot_path(&dir, &key), b"truncated").unwrap();
        fs::set_permissions(slot_path(&dir, &key), fs::Permissions::from_mode(0o600)).unwrap();
        assert!(snapshot(&source, 1 << 20).is_none());
        let unwritable = root.join("not-a-directory");
        fs::write(&unwritable, b"file").unwrap();
        assert!(!restore_snapshot(&unwritable, &pack, 1 << 20));
        let quota_dir = root.join("quota");
        fs::DirBuilder::new().mode(0o700).create(&quota_dir).unwrap();
        let quota_cache = open_cache_dir(&quota_dir, [9; 32]);
        quota_cache.publish_bounded(&[(key, obj.clone(), su.clone())], Some(1)).unwrap();
        assert!(!slot_path(&quota_dir, &key).exists());
        quota_cache.publish_bounded(&[(key, obj.clone(), su.clone())], Some(1024)).unwrap();
        let used = fs::metadata(slot_path(&quota_dir, &key)).unwrap().len();
        let mut another = key;
        another[0] ^= 1;
        quota_cache.publish_bounded(&[(another, obj, su)], Some(used)).unwrap();
        assert!(!slot_path(&quota_dir, &another).exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn namespace_policy_guards_overflow_uid_and_redirectable_ancestors() {
        let d = |uid, mode, dev| EntryMeta { is_dir: true, uid, mode, dev };
        let ov = 65534;

        // Normal host (init_user_ns): UID 0 is host root; overflow UID 65534 is real `nobody`.
        let host_map = parse_uid_map("         0          0 4294967295\n").unwrap();
        let host = NamespacePolicy::from_parts(1000, 0, Some(&host_map), Some(ov));
        assert!(host.trust_uid0 && host.unmapped_overflow.is_none());
        assert!(validate_chain(host, &[
            ("/", d(0, 0o555, 1)), ("/tmp", d(0, 0o1777, 2)), ("/tmp/work", d(1000, 0o700, 2)),
            ("/tmp/work/zorn", d(1000, 0o700, 2)), ("/tmp/work/zorn/native-fragments", d(1000, 0o700, 2)),
        ]));
        assert!(!validate_chain(host, &[
            ("/", d(0, 0o555, 1)), ("/tmp", d(0, 0o1777, 2)), ("/tmp/nobody", d(ov, 0o755, 2)),
            ("/tmp/nobody/zorn", d(1000, 0o700, 2)), ("/tmp/nobody/zorn/native-fragments", d(1000, 0o700, 2)),
        ]), "never trust nobody (65534) on the host");
        assert!(!validate_chain(host, &[
            ("/", d(0, 0o555, 1)), ("/tmp", d(0, 0o1777, 2)), ("/tmp/nobody", d(ov, 0o1777, 2)),
            ("/tmp/nobody/zorn", d(1000, 0o700, 2)), ("/tmp/nobody/zorn/native-fragments", d(1000, 0o700, 2)),
        ]), "never trust sticky nobody dir on the host");

        // Rootless userns mapping only invoking UID 1000, not host root.
        let rootless_map = parse_uid_map("      1000       1000          1\n").unwrap();
        let rootless = NamespacePolicy::from_parts(1000, ov, Some(&rootless_map), Some(ov));
        assert!(!rootless.trust_uid0 && rootless.unmapped_overflow == Some(ov));
        assert!(validate_chain(rootless, &[
            ("/", d(ov, 0o555, 1)), ("/home", d(ov, 0o755, 2)), ("/home/u", d(1000, 0o700, 2)),
            ("/home/u/.cache", d(1000, 0o755, 2)), ("/home/u/.cache/zorn", d(1000, 0o700, 2)),
            ("/home/u/.cache/zorn/native-fragments", d(1000, 0o700, 2)),
        ]));
        assert!(validate_chain(rootless, &[
            ("/", d(ov, 0o555, 1)), ("/tmp", d(ov, 0o1777, 2)), ("/tmp/work", d(1000, 0o700, 2)),
            ("/tmp/work/zorn", d(1000, 0o700, 2)), ("/tmp/work/zorn/native-fragments", d(1000, 0o700, 2)),
        ]));
        assert!(validate_chain(rootless, &[
            ("/", d(ov, 0o555, 1)), ("/var", d(ov, 0o755, 1)), ("/var/tmp", d(ov, 0o1777, 1)),
            ("/var/tmp/work", d(1000, 0o700, 1)), ("/var/tmp/work/zorn", d(1000, 0o700, 1)),
            ("/var/tmp/work/zorn/native-fragments", d(1000, 0o700, 1)),
        ]));
        // Reject unmapped foreign user's directory under /tmp (even if 0755 or sticky 01777).
        for mode in [0o755, 0o1777, 0o777] {
            assert!(!validate_chain(rootless, &[
                ("/", d(ov, 0o555, 1)), ("/tmp", d(ov, 0o1777, 2)), ("/tmp/bob", d(ov, mode, 2)),
                ("/tmp/bob/zorn", d(1000, 0o700, 2)), ("/tmp/bob/zorn/native-fragments", d(1000, 0o700, 2)),
            ]), "unmapped child of /tmp with mode {mode:o} must be rejected");
        }
        // Reject arbitrary sticky overflow-UID directories outside /tmp and /var/tmp.
        assert!(!validate_chain(rootless, &[
            ("/", d(ov, 0o555, 1)), ("/home", d(ov, 0o755, 2)), ("/home/bob", d(ov, 0o1777, 2)),
            ("/home/bob/zorn", d(1000, 0o700, 2)), ("/home/bob/zorn/native-fragments", d(1000, 0o700, 2)),
        ]));
        // Reject overflow-UID directory beneath an euid-owned directory.
        assert!(!validate_chain(rootless, &[
            ("/", d(ov, 0o555, 1)), ("/home", d(ov, 0o755, 2)), ("/home/u", d(1000, 0o700, 2)),
            ("/home/u/foreign", d(ov, 0o755, 2)), ("/home/u/foreign/zorn", d(1000, 0o700, 2)),
            ("/home/u/foreign/zorn/native-fragments", d(1000, 0o700, 2)),
        ]));
        // Reject non-sticky writable overflow-UID directory.
        assert!(!validate_chain(rootless, &[
            ("/", d(ov, 0o555, 1)), ("/shared", d(ov, 0o777, 1)),
            ("/shared/zorn", d(1000, 0o700, 1)), ("/shared/zorn/native-fragments", d(1000, 0o700, 1)),
        ]));
        // Reject overflow-UID `zorn` parent even when leaf is private.
        assert!(!validate_chain(rootless, &[
            ("/", d(ov, 0o555, 1)), ("/zorn", d(ov, 0o755, 1)), ("/zorn/native-fragments", d(1000, 0o700, 1)),
        ]));

        // Two-principal rootless namespace: mapped foreign UID 100000 is always rejected.
        let two_map = parse_uid_map("1000 1000 1\n100000 100000 1\n").unwrap();
        let two = NamespacePolicy::from_parts(1000, ov, Some(&two_map), Some(ov));
        assert!(!validate_chain(two, &[
            ("/", d(ov, 0o555, 1)), ("/tmp", d(ov, 0o1777, 2)), ("/tmp/agent", d(100000, 0o755, 2)),
            ("/tmp/agent/zorn", d(1000, 0o700, 2)), ("/tmp/agent/zorn/native-fragments", d(1000, 0o700, 2)),
        ]));

        // Inner UID 0 mapped to a foreign subuid is not trusted as host root.
        let subroot_map = parse_uid_map("0 100000 1\n1000 1000 1\n").unwrap();
        let subroot = NamespacePolicy::from_parts(1000, ov, Some(&subroot_map), Some(ov));
        assert!(!subroot.trust_uid0);
        assert!(!validate_chain(subroot, &[
            ("/", d(ov, 0o555, 1)), ("/tmp", d(0, 0o1777, 2)), ("/tmp/work", d(1000, 0o700, 2)),
            ("/tmp/work/zorn", d(1000, 0o700, 2)), ("/tmp/work/zorn/native-fragments", d(1000, 0o700, 2)),
        ]));

        // When overflow_uid itself is mapped inside the namespace, never treat it as host root.
        let wide_map = parse_uid_map("0 1000 1\n1 100000 65536\n").unwrap();
        let wide = NamespacePolicy::from_parts(1000, 0, Some(&wide_map), Some(ov));
        assert!(wide.unmapped_overflow.is_none());

        // Privileged 0->0 userns on host: host root is mapped to 0, so 65534 is a non-root user.
        let priv_map = parse_uid_map("0 0 1\n").unwrap();
        let priv_ns = NamespacePolicy::from_parts(0, 0, Some(&priv_map), Some(ov));
        assert!(priv_ns.unmapped_overflow.is_none());

        // Nested bwrap --ro-bind / / --unshare-user (`1000 0 1`, root owned by overflow_uid).
        let bwrap_ro_map = parse_uid_map("1000 0 1\n").unwrap();
        let bwrap_ro = NamespacePolicy::from_parts(1000, ov, Some(&bwrap_ro_map), Some(ov));
        assert_eq!(bwrap_ro.unmapped_overflow, Some(ov));
        assert!(validate_chain(bwrap_ro, &[
            ("/", d(ov, 0o555, 1)), ("/tmp", d(ov, 0o1777, 2)), ("/tmp/w", d(1000, 0o700, 2)),
            ("/tmp/w/zorn", d(1000, 0o700, 2)), ("/tmp/w/zorn/native-fragments", d(1000, 0o700, 2)),
        ]));

        // bwrap --unshare-user with synthetic euid-owned `/` crossing to host bind-mounted `/tmp`.
        let bwrap_synth = NamespacePolicy::from_parts(1000, 1000, Some(&rootless_map), Some(ov));
        assert!(validate_chain(bwrap_synth, &[
            ("/", d(1000, 0o755, 78)), ("/tmp", d(ov, 0o1777, 58)), ("/tmp/w", d(1000, 0o700, 58)),
            ("/tmp/w/zorn", d(1000, 0o700, 58)), ("/tmp/w/zorn/native-fragments", d(1000, 0o700, 58)),
        ]));
        assert!(!validate_chain(bwrap_synth, &[
            ("/", d(1000, 0o755, 78)), ("/foreign", d(ov, 0o755, 78)),
            ("/foreign/zorn", d(1000, 0o700, 78)), ("/foreign/zorn/native-fragments", d(1000, 0o700, 78)),
        ]), "overflow-UID dir on same device as synthetic root must be rejected");

        // Rootless map-root-user (`0 1000 1`, euid=0, host `/` appears as overflow_uid).
        let map_root = parse_uid_map("0 1000 1\n").unwrap();
        let rootless_zero = NamespacePolicy::from_parts(0, ov, Some(&map_root), Some(ov));
        assert_eq!(rootless_zero.unmapped_overflow, Some(ov));
        assert!(validate_chain(rootless_zero, &[
            ("/", d(ov, 0o555, 1)), ("/tmp", d(ov, 0o1777, 2)), ("/tmp/w", d(0, 0o700, 2)),
            ("/tmp/w/zorn", d(0, 0o700, 2)), ("/tmp/w/zorn/native-fragments", d(0, 0o700, 2)),
        ]));

        // Missing or malformed uid_map fails closed for overflow_uid.
        assert!(parse_uid_map("").is_none());
        assert!(parse_uid_map("1000 1000\n").is_none());
        let no_proc = NamespacePolicy::from_parts(1000, ov, None, Some(ov));
        assert!(no_proc.unmapped_overflow.is_none());
    }

    fn assert_standalone_trust_boundaries(root: &Path) {
        // Private cache opens, publishes and restores cleanly.
        let good = root.join("good");
        fs::DirBuilder::new().mode(0o700).create(&good).unwrap();
        let pinned = open_private_cache(&good).expect("private standalone cache should open");
        let cache = Cache { dir: pinned, profile: [7; 32] };
        let key = cache.key(b"unit");
        let obj = root.join("u.o");
        let su = root.join("u.su");
        fs::write(&obj, b"obj-bytes").unwrap();
        fs::write(&su, b"su-bytes").unwrap();
        cache.publish(&[(key, obj.clone(), su.clone())]).unwrap();

        // Renaming the cache root and replacing it with a symlink cannot redirect restore/publish.
        let moved = root.join("good-moved");
        let decoy = root.join("decoy");
        fs::DirBuilder::new().recursive(true).mode(0o700).create(decoy.join("zorn/native-fragments")).unwrap();
        fs::rename(&good, &moved).unwrap();
        symlink(&decoy, &good).unwrap();
        let out_obj = root.join("out.o");
        let out_su = root.join("out.su");
        assert!(cache.restore(&key, &out_obj, &out_su).unwrap());
        assert_eq!(fs::read(&out_obj).unwrap(), b"obj-bytes");
        assert_eq!(fs::read(&out_su).unwrap(), b"su-bytes");
        let mut key2 = key;
        key2[0] ^= 1;
        cache.publish(&[(key2, obj.clone(), su.clone())]).unwrap();
        assert!(slot_path(&moved.join("zorn/native-fragments"), &key2).is_file());
        assert!(!slot_path(&decoy.join("zorn/native-fragments"), &key2).exists());

        // Foreign-mode, symlinked, or damaged slot entries are never restored.
        let slot = slot_path(&moved.join("zorn/native-fragments"), &key);
        fs::set_permissions(&slot, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!cache.restore(&key, &out_obj, &out_su).unwrap());
        fs::remove_file(&slot).unwrap();
        symlink(slot_path(&moved.join("zorn/native-fragments"), &key2), &slot).unwrap();
        assert!(!cache.restore(&key, &out_obj, &out_su).unwrap());
        fs::remove_file(&slot).unwrap();
        fs::write(&slot, b"damaged").unwrap();
        fs::set_permissions(&slot, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(!cache.restore(&key, &out_obj, &out_su).unwrap());

        // Symlinked ancestor or component is rejected without creating subdirectories at target.
        let sym_target = root.join("sym-target");
        fs::DirBuilder::new().mode(0o700).create(&sym_target).unwrap();
        let sym_base = root.join("sym-base");
        symlink(&sym_target, &sym_base).unwrap();
        assert!(open_private_cache(&sym_base).is_none());
        assert!(!sym_target.join("zorn").exists(), "symlink must not be traversed to create directories");

        let sym_zorn_base = root.join("sym-zorn-base");
        fs::DirBuilder::new().mode(0o700).create(&sym_zorn_base).unwrap();
        symlink(&sym_target, sym_zorn_base.join("zorn")).unwrap();
        assert!(open_private_cache(&sym_zorn_base).is_none());
        assert!(!sym_target.join("native-fragments").exists());

        let sym_leaf_base = root.join("sym-leaf-base");
        fs::DirBuilder::new().recursive(true).mode(0o700).create(sym_leaf_base.join("zorn")).unwrap();
        symlink(&sym_target, sym_leaf_base.join("zorn/native-fragments")).unwrap();
        assert!(open_private_cache(&sym_leaf_base).is_none());

        let dangling = root.join("dangling");
        symlink(root.join("missing-target"), &dangling).unwrap();
        assert!(open_private_cache(&dangling).is_none());

        // ParentDir (`..`) components are rejected.
        assert!(open_private_cache(&root.join("good-moved/../good-moved")).is_none());

        // Group- or world-writable ancestors (even sticky when owned by invoking user) are rejected
        // before creating child directories.
        for mode in [0o770, 0o775, 0o777, 0o1777] {
            let writable = root.join(format!("writable-{mode:o}"));
            fs::DirBuilder::new().mode(0o700).create(&writable).unwrap();
            fs::set_permissions(&writable, fs::Permissions::from_mode(mode)).unwrap();
            let child = writable.join("cache");
            assert!(open_private_cache(&child).is_none(), "writable ancestor mode {mode:o} must be rejected");
            assert!(!child.exists(), "must not create cache below writable ancestor {mode:o}");
        }

        // Shared or non-writable leaf directory is rejected.
        let shared_leaf = root.join("shared-leaf");
        fs::DirBuilder::new().recursive(true).mode(0o700).create(shared_leaf.join("zorn/native-fragments")).unwrap();
        fs::set_permissions(shared_leaf.join("zorn/native-fragments"), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(open_private_cache(&shared_leaf).is_none());

        let ro_leaf = root.join("ro-leaf");
        fs::DirBuilder::new().recursive(true).mode(0o700).create(ro_leaf.join("zorn/native-fragments")).unwrap();
        fs::set_permissions(ro_leaf.join("zorn/native-fragments"), fs::Permissions::from_mode(0o500)).unwrap();
        assert!(open_private_cache(&ro_leaf).is_none());
        fs::set_permissions(ro_leaf.join("zorn/native-fragments"), fs::Permissions::from_mode(0o700)).unwrap();

        // Execute-only ancestor (like hardened 0711 /home) owned by user still opens via O_PATH.
        let xonly_parent = root.join("xonly");
        let xonly_cache = xonly_parent.join("cache");
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&xonly_cache).unwrap();
        fs::set_permissions(&xonly_parent, fs::Permissions::from_mode(0o111)).unwrap();
        assert!(open_private_cache(&xonly_cache).is_some());
        fs::set_permissions(&xonly_parent, fs::Permissions::from_mode(0o700)).unwrap();

        // Regular file at cache base is rejected.
        let not_dir = root.join("file");
        fs::write(&not_dir, b"x").unwrap();
        assert!(open_private_cache(&not_dir).is_none());
    }

    #[test]
    fn standalone_cache_open_enforces_trust_boundaries_and_pins_descriptor() {
        let root = temp_root("trust");
        assert_standalone_trust_boundaries(&root);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn standalone_cache_works_in_rootless_user_namespace() {
        if std::env::var_os("ZORN_TEST_ROOTLESS_CHILD").is_some() {
            let ov = read_overflow_uid().expect("overflowuid readable in rootless userns");
            let root_uid = fs::symlink_metadata("/").unwrap().uid();
            assert_eq!(root_uid, ov, "host / must appear as overflow UID in unmapped-root userns");
            let policy = NamespacePolicy::current(root_uid);
            assert_eq!(policy.unmapped_overflow, Some(ov));
            let root = temp_root("ns-child");
            assert_standalone_trust_boundaries(&root);
            // ZORN_CACHE=off stays disabled even inside a working rootless userns.
            let profile = CompilerProfile {
                cc: vec!["/usr/bin/cc".into()],
                args: Vec::new(),
                family: "gcc".into(),
                version: "0".into(),
                target: crate::Target { triple: "x86_64-unknown-linux-gnu".into() },
            };
            let off_dir = PathBuf::from(std::env::var_os("XDG_CACHE_HOME").unwrap());
            assert!(Cache::open(Path::new("/usr/bin/cc"), &[], &root, &profile).is_none(),
                "ZORN_CACHE=off must disable standalone cache");
            assert!(!off_dir.join("zorn").exists());
            fs::remove_dir_all(root).unwrap();
            return;
        }
        for flag in ["--map-current-user", "--map-root-user"] {
            let off_root = temp_root("ns-off");
            let off_dir = off_root.join("cache-off");
            fs::DirBuilder::new().mode(0o700).create(&off_dir).unwrap();
            let output = Command::new("unshare")
                .args(["--user", flag, "--"])
                .arg(std::env::current_exe().unwrap())
                .args(["--exact", "native_cache::tests::standalone_cache_works_in_rootless_user_namespace", "--nocapture"])
                .env("ZORN_TEST_ROOTLESS_CHILD", "1")
                .env("ZORN_CACHE", "off")
                .env("XDG_CACHE_HOME", &off_dir)
                .output();
            let _ = fs::remove_dir_all(&off_root);
            let output = output.expect("unshare must be runnable for rootless userns regression");
            assert!(
                output.status.success(),
                "unshare --user {flag} failed:\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}
