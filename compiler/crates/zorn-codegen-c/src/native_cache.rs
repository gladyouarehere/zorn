//! Optional trusted standalone object + stack-report cache (DESIGN.md §6/A90).
//! Direct-mapped slots bound storage even across crashes. Eviction replaces the directory
//! entry, never the inode a concurrent reader is validating.
use std::{collections::BTreeSet, fs::{self, File, OpenOptions}, io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt}, path::{Path, PathBuf}, process::Command};
use sha2::{Digest, Sha256};
use crate::CompilerProfile;

const MAGIC: &[u8] = b"zorn-native/v1\0";
const MAX_ENTRY: u64 = 2 << 20; // 256 slots plus one locked publication temporary.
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
        fs::write(obj, object)?;
        fs::write(su, report)?;
        Ok(true)
    }

    /// Only called after final qualification and successful bundle publication. A failed
    /// write, cache clash or unavailable lock never affects the candidate.
    pub(crate) fn publish(&self, entries: &[(Key, PathBuf, PathBuf)]) -> io::Result<()> {
        if entries.is_empty() { return Ok(()); }
        let lock = File::open(&self.dir)?;
        if lock.try_lock().is_err() { return Ok(()); }
        let tmp = self.dir.join(".pending");
        for (key, obj, su) in entries {
            let len = obj.metadata()?.len();
            if len + su.metadata()?.len() + (MAGIC.len() + 72) as u64 > MAX_ENTRY { continue; }
            let obj = fs::read(obj)?;
            let su = fs::read(su)?;
            let mut digest = Sha256::new();
            digest.update(key); digest.update(len.to_le_bytes()); digest.update(&obj); digest.update(&su);
            let _ = fs::remove_file(&tmp);
            let mut f = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
            for b in [MAGIC, key, &len.to_le_bytes(), &digest.finalize()[..], &obj, &su] { f.write_all(b)?; }
            drop(f);
            fs::rename(&tmp, self.slot(key))?;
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
