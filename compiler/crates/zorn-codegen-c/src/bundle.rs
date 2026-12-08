//! The Cell Bundle builder (DESIGN.md §6, §7.9): compile `generated.c` with the system C compiler,
//! qualify the final object's native stack use, check its symbols, and write every bundle file
//! under a temporary name followed by `rename`, so no bundle file is ever rewritten in place.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use zorn_check::Platform;
use zorn_ir::{Lineage, Manifest, ManifestBuild, ProgramIr};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::generate::{FragmentPlan, GenOptions, Generated, generate_for_bundle};
use crate::native_cache::{self, Cache};
use crate::stack::{StackReport, qualify_stack};
use crate::{CodegenError, RT_HEADER};

/// The undefined symbols a cell object may have (§6 "Symbols"), besides the toolchain's weak
/// start-up symbols.
pub const SYMBOL_ALLOW_LIST: &[&str] = &["memcpy", "memmove", "memset", "memcmp", "__stack_chk_fail"];
const WEAK_STARTUP: &[&str] = &["__cxa_finalize", "__gmon_start__", "_ITM_deregisterTMCloneTable", "_ITM_registerTMCloneTable"];

/// The fixed flags of §6, with the optimization level as a separate field.
const BASE_FLAGS: &[&str] = &["-std=c17", "-fPIC", "-shared", "-fvisibility=hidden", "-fno-strict-aliasing",
    "-ffp-contract=off", "-Wall", "-Wextra", "-Wpedantic", "-Werror"];

/// The supported code targets: LP64 little-endian (zorn-ir layout) with a frame primitive
/// (`zorn_rt.h`) and a qualified stack profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub triple: String,
}

/// Compiler launchers that run the compiler named after them without changing its arguments
/// (`$CC` may be `ccache gcc`). They are not part of the compiler's arguments.
const KNOWN_LAUNCHERS: &[&str] = &["ccache", "sccache", "distcc", "icecc"];

/// What the selected C compiler is and targets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompilerProfile {
    /// The launchers and the compiler program of the command, split on whitespace.
    pub cc: Vec<String>,
    /// The compiler arguments carried by the command itself (`$CC` may be `gcc -m64`). They take
    /// part in every compilation, so they are admitted and recorded like `extra_cflags`.
    pub args: Vec<String>,
    /// `gcc` or `clang`.
    pub family: String,
    pub version: String,
    pub target: Target,
}

impl CompilerProfile {
    /// The manifest's `build.cc`, e.g. `gcc 16.2.1`.
    pub fn identity(&self) -> String { format!("{} {}", self.family, self.version) }
}

/// Whether the native stack bound of §6/A28 must be established.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackPolicy {
    /// Qualify the final object; unknown profiles are `E_TARGET_UNSUPPORTED`.
    Qualify,
    /// Instrumented test builds (sanitizers, extra flags): no bound is claimed, and the report says
    /// so. Such a bundle is not qualified for a host.
    Unqualified,
}

#[derive(Debug, Clone)]
pub struct BuildOptions {
    /// The C compiler command; `None` means `$CC`, or `cc` when unset.
    pub cc: Option<String>,
    /// Optimization flag; `-O2` by default (§6).
    pub opt: String,
    /// Extra flags after the fixed ones (sanitizers). A qualified build accepts none.
    pub extra_cflags: Vec<String>,
    pub stack: StackPolicy,
    /// Program this bundle was verified against (`base_ir_hash`).
    pub lineage: Option<Lineage>,
}

impl Default for BuildOptions {
    fn default() -> Self {
        BuildOptions { cc: None, opt: "-O2".into(), extra_cflags: Vec::new(), stack: StackPolicy::Qualify, lineage: None }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolReport {
    pub exported: Vec<String>,
    pub undefined: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct BundleReport {
    pub dir: PathBuf,
    pub bundle_hash: String,
    pub binary: PathBuf,
    /// The on-disk manifest, artifact fields included.
    pub manifest: Manifest,
    pub generated: Generated,
    pub profile: CompilerProfile,
    pub flags: Vec<String>,
    /// Everything the C compiler printed; empty for a clean build.
    pub cc_output: String,
    /// `None` for an unqualified (instrumented) build.
    pub stack: Option<StackReport>,
    pub symbols: SymbolReport,
}

pub(crate) fn cc_failed(message: impl Into<String>, details: serde_json::Value) -> CodegenError {
    CodegenError::new("E_CC_FAILED", message, details)
}

/// A bundle destination that cannot be created or written (§8.4 `E_IO`): a filesystem problem, not a
/// compile failure, so it never reports `E_CC_FAILED`.
pub(crate) fn io_failed(path: &Path, action: &str, e: &std::io::Error) -> CodegenError {
    CodegenError::new("E_IO", format!("cannot {action} {}: {e}", path.display()),
        json!({"path": path, "action": action, "os_error": e.to_string()}))
}

fn unsupported(message: impl Into<String>, details: serde_json::Value) -> CodegenError {
    CodegenError::new("E_TARGET_UNSUPPORTED", message, details)
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn phase_clock() -> Option<u64> {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time) } != 0 { return None; }
    Some(time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64)
}

fn phase_trace(phase: &str, start: Option<u64>, ok: bool) {
    let (Some(start_ns), Some(end_ns)) = (start, phase_clock()) else { return; };
    let line = format!("ZORN_PHASE {}\n", json!({
        "phase": phase, "start_ns": start_ns, "end_ns": end_ns, "ok": ok,
        "base_ir_hash": null, "ir_hash": null
    }));
    let _ = std::io::stderr().lock().write_all(line.as_bytes());
}

/// A private scratch directory, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Self, CodegenError> {
        let base = std::env::temp_dir();
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700);
        for _ in 0..100 {
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
            let dir = base.join(format!("zorn-codegen-{}-{nanos}-{n}", std::process::id()));
            if builder.create(&dir).is_ok() { return Ok(Scratch(dir)); }
        }
        Err(cc_failed("cannot create a private build directory", json!({"dir": base})))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

fn cc_command(opts: &BuildOptions) -> Vec<String> {
    let cc = opts.cc.clone().or_else(|| std::env::var("CC").ok().filter(|s| !s.trim().is_empty())).unwrap_or_else(|| "cc".into());
    cc.split_whitespace().map(String::from).collect()
}

/// Splits a compiler command into its launchers and compiler program, and the compiler arguments
/// that follow the program.
fn split_command(command: &[String]) -> (Vec<String>, Vec<String>) {
    let is_launcher = |word: &String| KNOWN_LAUNCHERS.contains(&Path::new(word).file_name().and_then(|n| n.to_str()).unwrap_or(""));
    let program = command.iter().position(|w| !is_launcher(w)).unwrap_or(command.len().saturating_sub(1));
    let end = (program + 1).min(command.len());
    (command[..end].to_vec(), command[end..].to_vec())
}

/// Identifies the C compiler and its target from its predefined macros, as the whole command
/// (compiler arguments included) configures it.
pub fn detect_profile(cc: &[String]) -> Result<CompilerProfile, CodegenError> {
    let scratch = Scratch::new()?;
    let probe = scratch.0.join("probe.c");
    fs::write(&probe, "").map_err(|e| cc_failed(format!("cannot write a probe: {e}"), json!({})))?;
    let (program, args) = cc.split_first().ok_or_else(|| unsupported("no C compiler is configured", json!({})))?;
    let output = Command::new(program).args(args).args(["-std=c17", "-E", "-dM"]).arg(&probe).output()
        .map_err(|e| cc_failed(format!("cannot run the C compiler {}: {e}", cc.join(" ")), json!({"cc": cc})))?;
    if !output.status.success() {
        return Err(cc_failed("the C compiler failed to report its predefined macros",
            json!({"cc": cc, "output": String::from_utf8_lossy(&output.stderr)})));
    }
    let mut macros = BTreeMap::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let mut parts = line.splitn(3, ' ');
        if let (Some("#define"), Some(name)) = (parts.next(), parts.next()) {
            macros.insert(name.to_string(), parts.next().unwrap_or("").to_string());
        }
    }
    let get = |n: &str| macros.get(n).cloned().unwrap_or_default();
    let (family, version) = if macros.contains_key("__clang__") {
        ("clang", format!("{}.{}.{}", get("__clang_major__"), get("__clang_minor__"), get("__clang_patchlevel__")))
    } else if macros.contains_key("__GNUC__") && !macros.contains_key("__INTEL_COMPILER") {
        ("gcc", format!("{}.{}.{}", get("__GNUC__"), get("__GNUC_MINOR__"), get("__GNUC_PATCHLEVEL__")))
    } else {
        return Err(unsupported("the C compiler is neither gcc nor clang; no stack profile exists for it", json!({"cc": cc})));
    };
    let lp64 = macros.contains_key("__LP64__") && get("__BYTE_ORDER__") == "__ORDER_LITTLE_ENDIAN__";
    let triple = if lp64 && macros.contains_key("__x86_64__") && macros.contains_key("__linux__") && macros.contains_key("__gnu_linux__") {
        "x86_64-unknown-linux-gnu"
    } else {
        return Err(unsupported("the C compiler's target has no qualified profile; supported: x86_64-unknown-linux-gnu",
            json!({"cc": cc, "family": family})));
    };
    let (program, args) = split_command(cc);
    Ok(CompilerProfile { cc: program, args, family: family.into(), version, target: Target { triple: triple.into() } })
}

fn temporary(path: &Path, mode: u32) -> std::io::Result<(PathBuf, fs::File)> {
    let dir = path.parent().unwrap_or(Path::new("."));
    loop {
        let name = format!(".zorn-tmp-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed));
        if path.file_name().is_some_and(|dest| dest == name.as_str()) { continue; }
        let tmp = dir.join(name);
        match fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&tmp) {
            Ok(file) => return Ok((tmp, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

/// Writes `bytes` through a temporary file and atomically replaces `path`.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_atomic_inner(path, bytes, None)
}

/// Publish only if the regular file still matches the input snapshot.
pub fn write_atomic_checked(path: &Path, bytes: &[u8], original: &[u8], metadata: &fs::Metadata) -> std::io::Result<()> {
    write_atomic_inner(path, bytes, Some((original, metadata)))
}

fn write_atomic_inner(path: &Path, bytes: &[u8], expected: Option<(&[u8], &fs::Metadata)>) -> std::io::Result<()> {
    let mode = match fs::metadata(path) {
        Ok(meta) => meta.is_file().then(|| meta.permissions().mode() & 0o777),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let (tmp, mut f) = temporary(path, if mode.is_some() { 0o600 } else { 0o666 })?;
    let result = (|| {
        f.write_all(bytes)?;
        if let Some(mode) = mode {
            f.set_permissions(fs::Permissions::from_mode(mode))?;
        }
        f.sync_all()?;
        drop(f);
        if let Some((original, metadata)) = expected {
            check_snapshot(path, original, metadata)?;
        }
        fs::rename(&tmp, path)
    })();
    if result.is_err() { let _ = fs::remove_file(&tmp); }
    result
}

fn check_snapshot(path: &Path, original: &[u8], expected: &fs::Metadata) -> std::io::Result<()> {
    let changed = || std::io::Error::other("input changed since it was read");
    let same = |m: &fs::Metadata| m.is_file() && m.dev() == expected.dev() && m.ino() == expected.ino()
        && m.len() == expected.len() && m.mtime() == expected.mtime() && m.mtime_nsec() == expected.mtime_nsec()
        && m.ctime() == expected.ctime() && m.ctime_nsec() == expected.ctime_nsec();
    if !same(&fs::symlink_metadata(path).map_err(|_| changed())?) { return Err(changed()); }
    let mut file = fs::File::open(path).map_err(|_| changed())?;
    if !same(&file.metadata()?) { return Err(changed()); }
    let mut remaining = original;
    let mut buf = [0; 8192];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 { break; }
        if remaining.len() < n || remaining[..n] != buf[..n] { return Err(changed()); }
        remaining = &remaining[n..];
    }
    if !remaining.is_empty() || !same(&file.metadata()?) || !same(&fs::symlink_metadata(path).map_err(|_| changed())?) {
        return Err(changed());
    }
    // POSIX rename cannot conditionally replace an unchanged inode; a final race remains.
    Ok(())
}

/// Copy a file through an exclusively created temporary name and publish it atomically.
pub fn copy_atomic(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut source = fs::File::open(from)?;
    let permissions = source.metadata()?.permissions();
    let (tmp, mut dest) = temporary(to, 0o600)?;
    let result = (|| {
        std::io::copy(&mut source, &mut dest)?;
        dest.set_permissions(permissions)?;
        dest.sync_all()?;
        drop(dest);
        fs::rename(&tmp, to)
    })();
    if result.is_err() { let _ = fs::remove_file(&tmp); }
    result
}

/// Refuse to publish over an input (including aliases) using metadata from its original read.
pub fn ensure_distinct_output(output: &Path, inputs: &[(PathBuf, fs::Metadata)]) -> Result<(), CodegenError> {
    if !inputs.is_empty() && let Ok(metadata) = fs::metadata(output)
        && let Some((source, _)) = inputs.iter().find(|(_, input)| (input.dev(), input.ino()) == (metadata.dev(), metadata.ino()))
    {
        return Err(CodegenError::new("E_IO", format!("cannot write {}: would replace input {}", output.display(), source.display()),
            json!({"path": output, "input": source})));
    }
    Ok(())
}

/// Checks that `so` exports only `export` and imports only allow-listed symbols (§6 "Symbols").
pub fn check_symbols(so: &Path, export: &str, check_undefined: bool) -> Result<SymbolReport, CodegenError> {
    let run = |flag: &str| {
        let out = Command::new("nm").args(["-D", flag]).arg(so).output()
            .map_err(|e| cc_failed(format!("cannot run nm to check the built object: {e}"), json!({"tool": "nm", "flag": flag})))?;
        if !out.status.success() {
            return Err(cc_failed("nm cannot read the built object",
                json!({"tool": "nm", "flag": flag, "output": String::from_utf8_lossy(&out.stderr)})));
        }
        Ok(out.stdout)
    };
    let symbols = |out: &[u8]| -> Vec<(String, String)> {
        String::from_utf8_lossy(out).lines().filter_map(|l| {
            let mut cols: Vec<&str> = l.split_whitespace().collect();
            let name = cols.pop()?;
            let kind = cols.pop()?.to_string();
            Some((kind, name.split('@').next().unwrap_or(name).to_string()))
        }).collect()
    };
    let exported: Vec<String> = symbols(&run("--defined-only")?).into_iter().map(|(_, n)| n).collect();
    let undefined_syms = symbols(&run("--undefined-only")?);
    if exported != [export] {
        return Err(cc_failed(format!("the object must export exactly {export}"), json!({"exported": exported})));
    }
    let bad: Vec<&String> = undefined_syms.iter().filter(|(kind, name)| {
        !(SYMBOL_ALLOW_LIST.contains(&name.as_str()) || (kind == "w" && WEAK_STARTUP.contains(&name.as_str())))
    }).map(|(_, n)| n).collect();
    if check_undefined && !bad.is_empty() {
        return Err(cc_failed("the object needs symbols outside the allow-list", json!({"undefined": bad, "allowed": SYMBOL_ALLOW_LIST})));
    }
    Ok(SymbolReport { exported, undefined: undefined_syms.into_iter().map(|(_, n)| n).collect() })
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Generates, compiles, qualifies and writes the bundle of a verified program into `out_dir`
/// (created if needed). Building the same program twice gives an identical `generated.c` and
/// `bundle_hash`.
pub fn build_bundle(ir: &ProgramIr, platform: &Platform, out_dir: &Path, opts: &BuildOptions) -> Result<BundleReport, CodegenError> {
    build_bundle_preserving(ir, platform, out_dir, opts, &[])
}

/// Build without replacing the input files identified by metadata from their original reads.
pub fn build_bundle_preserving(
    ir: &ProgramIr, platform: &Platform, out_dir: &Path, opts: &BuildOptions, inputs: &[(PathBuf, fs::Metadata)],
) -> Result<BundleReport, CodegenError> {
    build_with(out_dir, opts, inputs, |triple| generate_for_bundle(ir, &GenOptions { platform, lineage: opts.lineage.as_ref(), triple }))
}

/// The builder shared by program and patch bundles: `generator` produces the translation unit for the
/// detected target triple.
pub(crate) fn build_with(
    out_dir: &Path, opts: &BuildOptions, inputs: &[(PathBuf, fs::Metadata)],
    generator: impl FnOnce(&str) -> Result<Generated, CodegenError>,
) -> Result<BundleReport, CodegenError>
{
    let trace = std::env::var_os("ZORN_PHASE_TRACE").as_deref() == Some(std::ffi::OsStr::new("1"));
    let build_start = trace.then(phase_clock).flatten();
    let result = build_with_tracing(out_dir, opts, inputs, generator, trace);
    if trace { phase_trace("c_build", build_start, result.is_ok()); }
    result
}

fn build_with_tracing(
    out_dir: &Path, opts: &BuildOptions, inputs: &[(PathBuf, fs::Metadata)],
    generator: impl FnOnce(&str) -> Result<Generated, CodegenError>, trace: bool,
) -> Result<BundleReport, CodegenError> {
    let profile = build_profile(opts)?;
    let generation_start = trace.then(phase_clock).flatten();
    let start = Instant::now();
    let generated = generator(&profile.target.triple);
    let codegen = start.elapsed();
    if trace { phase_trace("c_generation", generation_start, generated.is_ok()); }
    let mut generated = generated?;
    let bundle_hash = sha256_hex(generated.c_source.as_bytes());
    let binary_name = format!("cell-{}.so", &bundle_hash[..16]);
    let native = compile(&generated.c_source, generated.fragments.take().as_ref(), &generated.checked_functions, "zorn_cell_describe", profile, opts)?;

    let mut manifest = generated.manifest.clone();
    manifest.bundle_hash = Some(bundle_hash.clone());
    manifest.binary = Some(binary_name.clone());
    manifest.build = Some(ManifestBuild { cc: native.profile.identity(), flags: native.flags.join(" ") });
    let manifest_json = zorn_ir::emit_manifest(&manifest).map_err(|e| CodegenError::new("E_INTERNAL", format!("manifest: {e}"), json!({})))?;

    fs::create_dir_all(out_dir).map_err(|e| io_failed(out_dir, "create", &e))?;
    let binary = out_dir.join(&binary_name);
    let files = [
        ("generated.c", generated.c_source.as_bytes()),
        ("zorn_rt.h", RT_HEADER.as_bytes()),
        ("ir.json", generated.ir_json.as_slice()),
        ("source.zorn", generated.source.as_bytes()),
    ];
    if !inputs.is_empty() {
        for name in files.iter().map(|(name, _)| *name).chain([binary_name.as_str(), "manifest.json"]) {
            ensure_distinct_output(&out_dir.join(name), inputs)?;
        }
    }
    let write = |name: &str, bytes: &[u8]| {
        let path = out_dir.join(name);
        write_atomic(&path, bytes).map_err(|e| io_failed(&path, "write", &e))
    };
    for (name, bytes) in files { write(name, bytes)?; }
    native.publish(&binary).map_err(|e| io_failed(&binary, "write", &e))?;
    // The manifest names the binary, so it is published last.
    write("manifest.json", &manifest_json)?;
    if let Some(cache) = &native.cache { let _ = cache.publish(&native.pending); }
    if let Some(path) = std::env::var_os("ZORN_NATIVE_TIMINGS") {
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        // A timing destination must never alter an input or a just-qualified bundle file.
        if let Ok(mut f) = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path) {
            let _ = writeln!(f, "{}", json!({"codegen_ms": ms(codegen), "compile_ms": ms(native.work.compile),
                "link_ms": ms(native.work.link), "qualify_ms": ms(native.work.qualify), "hits": native.work.hits,
                "misses": native.work.misses}));
        }
    }

    Ok(BundleReport { dir: out_dir.to_path_buf(), bundle_hash, binary, manifest, generated, profile: native.profile,
        flags: native.flags, cc_output: native.cc_output, stack: native.stack, symbols: native.symbols })
}

pub(crate) fn build_profile(opts: &BuildOptions) -> Result<CompilerProfile, CodegenError> {
    let profile = detect_profile(&cc_command(opts))?;
    if opts.stack == StackPolicy::Qualify {
        // One admission policy for every carrier of compiler arguments: the command itself and
        // `extra_cflags` both change what is compiled, and neither has a qualified profile.
        if !profile.args.is_empty() || !opts.extra_cflags.is_empty() {
            return Err(unsupported("extra C flags select a build profile without a stack qualification",
                json!({"cc": profile.cc, "cc_args": profile.args, "extra_cflags": opts.extra_cflags})));
        }
        if !matches!(opts.opt.as_str(), "-O0" | "-O1" | "-O2" | "-O3" | "-Os") {
            return Err(unsupported(format!("optimization flag {} has no qualified profile", opts.opt), json!({"opt": opts.opt})));
        }
    }
    Ok(profile)
}

pub(crate) struct NativeBuild {
    scratch: Scratch,
    cache: Option<Cache>,
    pending: Vec<([u8; 32], PathBuf, PathBuf)>,
    work: NativeWork,
    pub profile: CompilerProfile,
    pub flags: Vec<String>,
    pub cc_output: String,
    pub stack: Option<StackReport>,
    pub symbols: SymbolReport,
}

const OBJECT: &str = "generated.so";

impl NativeBuild {
    pub fn publish(&self, path: &Path) -> std::io::Result<()> {
        copy_atomic(&self.scratch.0.join(OBJECT), path)
    }
}

#[derive(Default)]
struct NativeWork {
    compile: Duration,
    link: Duration,
    qualify: Duration,
    hits: usize,
    misses: usize,
}

fn run(cmd: &mut Command, profile: &CompilerProfile, flags: &[impl AsRef<str>]) -> Result<std::process::Output, CodegenError> {
    let out = cmd.output().map_err(|e| cc_failed(format!("cannot run the C compiler: {e}"), json!({"cc": profile.cc})))?;
    if !out.status.success() {
        return Err(cc_failed("the C compiler rejected the generated code (a code-generator bug)",
            json!({"cc": profile.identity(), "flags": flags.iter().map(AsRef::as_ref).collect::<Vec<_>>().join(" "),
                "status": out.status.code(), "output": format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))})));
    }
    Ok(out)
}

/// Compile and admit the same native object contract for cells, patches and REPL units.
pub(crate) fn compile(source: &str, fragments: Option<&FragmentPlan>, checked: &[String], export: &str, profile: CompilerProfile, opts: &BuildOptions)
    -> Result<NativeBuild, CodegenError>
{
    let qualify = opts.stack == StackPolicy::Qualify;
    let scratch = Scratch::new()?;
    let io = |e: std::io::Error| cc_failed(format!("cannot write the build directory: {e}"), json!({}));
    let start = Instant::now();
    fs::write(scratch.0.join("zorn_rt.h"), RT_HEADER).map_err(io)?;
    // Every argument the compiler receives besides its input and output, in invocation order, so
    // the manifest's `build.flags` describes the actual compilation whatever carried an argument.
    let mut flags: Vec<String> = profile.args.clone();
    flags.extend(BASE_FLAGS.iter().map(|s| s.to_string()));
    flags.insert(profile.args.len() + 1, opts.opt.clone());
    if qualify { flags.push("-fstack-usage".into()); }
    flags.extend(opts.extra_cflags.iter().cloned());
    let mut work = NativeWork::default();
    let mut cache = None;
    let mut pending = Vec::new();
    let mut cc_output = String::new();
    if let Some((plan, cc)) = fragments.filter(|_| qualify).and_then(|p| native_cache::system_cc(&profile).map(|cc| (p, cc))) {
        let dir = &scratch.0;
        let part_c = dir.join("part.c");
        let part_i = dir.join("part.i");
        let mut cflags: Vec<&str> = flags.iter().map(String::as_str).filter(|s| *s != "-shared").collect();
        cflags.push("-pipe");
        if profile.family == "clang" {
            cflags.extend(["-fdebug-compilation-dir=.", "-fcoverage-compilation-dir=."]);
        }
        fs::write(&part_i, []).map_err(io)?;
        cache = Cache::open(&cc, &cflags, dir, &profile);
        let mut objects = Vec::with_capacity(plan.units.len());
        for (i, body) in plan.units.iter().enumerate() {
            let name = format!("part-{i}.o");
            let obj = dir.join(&name);
            let su = dir.join(format!("part-{i}.su"));
            objects.push(name);
            let mut f = fs::File::create(&part_c).map_err(io)?;
            f.write_all(plan.prelude.as_bytes()).and_then(|_| f.write_all(body.as_bytes())).map_err(io)?;
            let metadata = i + 1 == plan.units.len();
            if metadata { f.write_all(&source.as_bytes()[plan.metadata_start..]).map_err(io)?; }
            drop(f);
            // Metadata is always regenerated. Only key reusable bodies; the preprocessor
            // output consumed on a miss includes actual transitive includes and macros.
            let key = if let Some(c) = cache.as_ref().filter(|_| !metadata) {
                let pp = run(native_cache::command(&cc).args(&cflags).args(["-E", "part.c"]).current_dir(dir), &profile, &cflags)?;
                cc_output.push_str(&String::from_utf8_lossy(&pp.stderr));
                let key = c.key(&pp.stdout);
                if c.restore(&key, &obj, &su).unwrap_or(false) { work.hits += 1; continue; }
                fs::write(&part_i, pp.stdout).map_err(io)?;
                Some(key)
            } else { None };
            let input = if key.is_some() { "part.i" } else { "part.c" };
            let out = run(native_cache::command(&cc).args(&cflags).args(["-c", input, "-o", "part.o"]).current_dir(dir), &profile, &cflags)?;
            work.misses += 1;
            fs::rename(dir.join("part.o"), &obj).map_err(io)?;
            fs::rename(dir.join("part.su"), &su).map_err(io)?;
            if let Some(k) = key.filter(|_| out.stdout.is_empty() && out.stderr.is_empty()) { pending.push((k, obj, su)); }
            cc_output.push_str(&String::from_utf8_lossy(&out.stdout));
            cc_output.push_str(&String::from_utf8_lossy(&out.stderr));
        }
        work.compile = start.elapsed();
        let link = Instant::now();
        let out = run(native_cache::command(&cc).arg("-shared").args(objects).args(["-o", OBJECT]).current_dir(dir), &profile, &["-shared"])?;
        cc_output.push_str(&String::from_utf8_lossy(&out.stdout));
        cc_output.push_str(&String::from_utf8_lossy(&out.stderr));
        work.link = link.elapsed();
        flags = cflags.into_iter().map(str::to_owned).chain(["-c".into(), "-shared".into()]).collect();
    } else {
        fs::write(scratch.0.join("generated.c"), source).map_err(io)?;
        let (program, args) = profile.cc.split_first().expect("detect_profile checked the command");
        let out = run(Command::new(program).args(args).args(&flags).args(["-I.", "generated.c", "-o", OBJECT])
            .current_dir(&scratch.0), &profile, &flags)?;
        cc_output.push_str(&String::from_utf8_lossy(&out.stdout));
        cc_output.push_str(&String::from_utf8_lossy(&out.stderr));
        work.compile = start.elapsed(); // Monolithic driver's compile + link.
        work.misses = 1;
    }
    let qualification = Instant::now();
    let so = scratch.0.join(OBJECT);
    let stack = if qualify {
        Some(qualify_stack(&scratch.0, &so, checked, &format!("{} {} {}", profile.target.triple, profile.identity(), opts.opt))?)
    } else { None };
    let symbols = check_symbols(&so, export, qualify)?;
    work.qualify = qualification.elapsed();
    Ok(NativeBuild { scratch, profile, flags, cc_output, stack, symbols, cache, pending, work })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_checked_refuses_changed_replaced_and_deleted_inputs() {
        let dir = Scratch::new().unwrap();
        let path = dir.0.join("source");
        let original = b"original";
        for change in 0..4 {
            fs::write(&path, original).unwrap();
            let metadata = fs::metadata(&path).unwrap();
            match change {
                0 => fs::write(&path, b"edited!!").unwrap(),
                1 => {
                    let replacement = dir.0.join("replacement");
                    fs::write(&replacement, original).unwrap();
                    fs::rename(replacement, &path).unwrap();
                }
                2 => fs::remove_file(&path).unwrap(),
                _ => {}
            }
            let result = write_atomic_checked(&path, b"formatted", original, &metadata);
            if change == 3 {
                result.unwrap();
                assert_eq!(fs::read(&path).unwrap(), b"formatted");
            } else {
                assert!(result.is_err());
                if change == 2 { assert!(!path.exists()); }
                else { assert_eq!(fs::read(&path).unwrap(), if change == 0 { b"edited!!" } else { original }); }
            }
            assert_eq!(fs::read_dir(&dir.0).unwrap().count(), usize::from(change != 2));
        }
    }

    #[test]
    fn atomic_write_and_copy_maximum_basename() {
        let dir = Scratch::new().unwrap();
        let path = dir.0.join("x".repeat(255));
        write_atomic(&path, b"first").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        write_atomic(&path, b"second").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"second");
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o640);
        let source = dir.0.join("source");
        fs::write(&source, b"copy").unwrap();
        fs::set_permissions(&source, fs::Permissions::from_mode(0o751)).unwrap();
        copy_atomic(&source, &path).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"copy");
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o751);
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
    }

    #[test]
    fn generation_failure_traces_both_reached_phases() {
        if std::env::var_os("ZORN_TEST_PHASE_CHILD").is_some() {
            let opts = BuildOptions { cc: Some("cc".into()), ..BuildOptions::default() };
            let result = build_with(Path::new("."), &opts, &[], |_| Err(CodegenError::new("E_INTERNAL", "generator failed", json!({}))));
            assert!(result.is_err());
            return;
        }
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "bundle::tests::generation_failure_traces_both_reached_phases", "--nocapture"])
            .env("ZORN_PHASE_TRACE", "1").env("ZORN_TEST_PHASE_CHILD", "1").output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let stderr = String::from_utf8(output.stderr).unwrap();
        let events: Vec<serde_json::Value> = stderr.lines().filter_map(|s| s.strip_prefix("ZORN_PHASE "))
            .map(|s| serde_json::from_str(s).unwrap()).collect();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0]["phase"], "c_generation");
        assert_eq!(events[1]["phase"], "c_build");
        for event in &events {
            assert_eq!(event["ok"], false);
            assert!(event["start_ns"].as_u64().unwrap() <= event["end_ns"].as_u64().unwrap());
        }
        assert!(events[1]["start_ns"].as_u64() <= events[0]["start_ns"].as_u64());
        assert!(events[0]["end_ns"].as_u64() <= events[1]["end_ns"].as_u64());
    }
}
