//! The compiler pipeline shared by the offline commands and by `run`, `verify` and `patch`:
//! read, parse, lower, verify, finalize and build.

use std::collections::HashMap;
use std::fs::{File, Metadata};
use std::io::{Read, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use zorn_check::{Certificates, Options, PatchBase, PatchOutcome, Platform, verify_patch, verify_patch_with};
use zorn_codegen_c::{BuildOptions, BundleReport, CodegenError, PatchBuild, build_bundle, build_bundle_preserving, build_patch_bundle};
use zorn_ir::{FinalIr, Lineage, Manifest, ProgramIr};
use zorn_syntax::{Diagnostic, FileKind, Patch, Program, diag::Severity};
use serde_json::{Value, json};

use crate::native_project::{NativeProject, build_adapter};
use crate::output::{Ctx, EXIT_DIAGNOSTICS, EXIT_TARGET, Failure};
use crate::project_input::{self, InputBudget, Project};
use crate::reuse_store::Store;

fn phase_clock() -> Option<u64> {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time) } != 0 { return None; }
    Some(time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64)
}

fn verification_trace(start: Option<u64>, base: &str, outcome: &PatchOutcome) {
    let (Some(start_ns), Some(end_ns)) = (start, phase_clock()) else { return; };
    let ok = outcome.merged.is_some() && !outcome.diagnostics.iter().any(|d| d.severity == Severity::Error);
    let line = format!("ZORN_PHASE {}\n", json!({
        "phase": "verification", "start_ns": start_ns, "end_ns": end_ns, "ok": ok,
        "base_ir_hash": base, "ir_hash": outcome.merged.as_ref().map(|m| &m.ir_hash)
    }));
    let _ = std::io::stderr().lock().write_all(line.as_bytes());
}

/// A source file and the label its diagnostics carry.
pub struct Source {
    pub path: PathBuf,
    pub label: String,
    pub text: String,
    pub bytes: Vec<u8>,
}

pub fn read_source(ctx: &mut Ctx, path: &str) -> Result<Source, Failure> {
    read_source_at(ctx, path, PathBuf::from(path))
}

pub fn read_source_at(ctx: &mut Ctx, label: &str, path: PathBuf) -> Result<Source, Failure> {
    read_source_recorded(ctx, label, path, None)
}

fn read_source_recorded(
    ctx: &mut Ctx, label: &str, path: PathBuf, inputs: Option<&mut Vec<(PathBuf, Metadata)>>,
) -> Result<Source, Failure> {
    let io = |e| Failure::io(label, "read", &e);
    let bytes = if let Some(inputs) = inputs {
        let mut file = File::open(&path).map_err(io)?;
        let metadata = file.metadata().map_err(io)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(io)?;
        inputs.push((path.clone(), metadata));
        bytes
    } else {
        std::fs::read(&path).map_err(io)?
    };
    // The lexer reports invalid UTF-8 with a position; keep the bytes lossless for it.
    let text = String::from_utf8(bytes.clone()).unwrap_or_else(|_| String::from_utf8_lossy(&bytes).into_owned());
    let source = Source { path, label: label.to_string(), text, bytes };
    ctx.add_source(&source.label, &source.text);
    Ok(source)
}

/// Parses a file; parse errors are recorded and stop the pipeline.
pub fn parse(ctx: &mut Ctx, src: &Source) -> Result<Program, Failure> {
    parse_bytes(ctx, &src.bytes, &src.label)
}

pub fn parse_bytes(ctx: &mut Ctx, bytes: &[u8], label: &str) -> Result<Program, Failure> {
    parsed(ctx, zorn_syntax::parse_program(bytes, label))
}

fn parsed(ctx: &mut Ctx, (ast, diagnostics): (Option<Program>, Vec<Diagnostic>)) -> Result<Program, Failure> {
    let errors = ctx.extend(diagnostics);
    match ast {
        Some(ast) if !errors => Ok(ast),
        _ => Err(Failure::diagnostics(&ctx.diagnostics)),
    }
}

pub fn is_project(path: &str) -> bool { path.trim_end_matches('/').ends_with(".zornproj") }

/// A project always contains program declarations. A single file may also be a standalone patch.
pub fn parse_file(ctx: &mut Ctx, path: &str) -> Result<Program, Failure> {
    let (ast, native) = parse_build_input(ctx, path, None)?;
    require_base_project(native.as_ref())?;
    Ok(ast)
}

pub fn parse_build_input(ctx: &mut Ctx, path: &str, mut inputs: Option<&mut Vec<(PathBuf, Metadata)>>)
    -> Result<(Program, Option<NativeProject>), Failure> {
    if !is_project(path) {
        let src = read_source_recorded(ctx, path, PathBuf::from(path), inputs)?;
        return Ok((parse(ctx, &src)?, None));
    }
    if ctx.project_input_budget.is_none() {
        ctx.project_input_budget = Some(InputBudget::from_env()?);
    }
    let budget = ctx.project_input_budget.as_mut().expect("project budget initialized");
    let project = project_input::read_with_budget(path, budget, |label, metadata| {
        if let Some(inputs) = inputs.as_deref_mut() {
            inputs.try_reserve(1).map_err(|e| project_input::allocation(label, e))?;
            inputs.push((PathBuf::from(label), metadata));
        }
        Ok(())
    })?;
    let units = project.units;
    drop(project.manifests);
    let result = zorn_syntax::parse_modules(&units, 0);
    if !ctx.json {
        // Keep the original text for subsequent diagnostics without cloning valid UTF-8 members.
        for (label, bytes) in units.into_iter().flat_map(|unit| unit.members) {
            ctx.sources.try_reserve(1).map_err(|e| project_input::allocation(&label, e))?;
            let source = String::from_utf8(bytes)
                .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
            ctx.sources.insert(label, source);
        }
    }
    Ok((parsed(ctx, result)?, project.native))
}

/// The program and every library it imports compose into one program (DESIGN.md §10.6.6); unit 0
/// is the program.
pub fn parse_project(ctx: &mut Ctx, project: &Project) -> Result<Program, Failure> {
    require_base_project(project.native.as_ref())?;
    let result = zorn_syntax::parse_modules(&project.units, 0);
    if !ctx.json {
        ctx.sources.extend(project.units.iter().flat_map(|unit| unit.members.iter())
            .map(|(label, bytes)| (label.clone(), String::from_utf8_lossy(bytes).into_owned())));
    }
    parsed(ctx, result)
}

fn file_kind_error(ctx: &mut Ctx, ast: &Program, expected: &str) -> Failure {
    let span = ast.span.clone();
    let message = if expected == "program" { "Expected a complete program, not a patch" } else { "Expected a patch, not a program" };
    ctx.extend([zorn_syntax::Diagnostic {
        code: "E_FILE_KIND", severity: zorn_syntax::diag::Severity::Error, message: message.into(), span,
        details: json!({"expected": expected}), fixes: Vec::new(),
    }]);
    Failure::diagnostics(&ctx.diagnostics)
}

/// Lowers and verifies a complete program. On success the IR is elaborated (ready to build).
pub fn check(ctx: &mut Ctx, ast: Program) -> Result<ProgramIr, Failure> {
    check_inner(ctx, ast, None, Platform::base())
}

/// Verify a complete program and collect its reusable unit certificates in the same pass.
pub fn check_certified(ctx: &mut Ctx, ast: Program) -> Result<(ProgramIr, Certificates), Failure> {
    let mut certificates = Certificates::default();
    let ir = check_inner(ctx, ast, Some(&mut certificates), Platform::base())?;
    Ok((ir, certificates))
}

fn check_inner(ctx: &mut Ctx, ast: Program, certificates: Option<&mut Certificates>, platform: &Platform) -> Result<ProgramIr, Failure> {
    if !matches!(ast.kind, FileKind::Program(_)) { return Err(file_kind_error(ctx, &ast, "program")); }
    let (mut ir, mut diagnostics) = zorn_ir::lower(ast);
    if !diagnostics.iter().any(|d| d.severity == Severity::Error) {
        if let Some(certificates) = certificates {
            let (checked, collected, _) = zorn_check::check_program_reusing(&mut ir, platform, &Options::default(), None);
            diagnostics.extend(checked);
            *certificates = collected;
        } else {
            diagnostics.extend(zorn_check::check_program(&mut ir, platform, &Options::default()));
        }
    }
    // Both passes sort by byte offset. Offsets restart at zero in each project member.
    if let Some((first, rest)) = diagnostics.split_first()
        && rest.iter().any(|d| d.span.file != first.span.file)
        && let FileKind::Program(items) = &ir.ast.kind
    {
        let order: HashMap<_, _> = items.chunk_by(|a, b| a.span.file == b.span.file).enumerate()
            .map(|(i, group)| (group[0].span.file.as_ref(), i)).collect();
        diagnostics.sort_by_key(|d| (order.get(d.span.file.as_ref()).copied().unwrap_or(usize::MAX), d.span.start));
    }
    if ctx.extend(diagnostics) { return Err(Failure::diagnostics(&ctx.diagnostics)); }
    Ok(ir)
}

/// Reads and verifies one complete program, either a single file or an explicit project.
pub fn check_file(ctx: &mut Ctx, path: &str) -> Result<ProgramIr, Failure> {
    let ast = parse_file(ctx, path)?;
    check(ctx, ast)
}

pub fn finalize(ir: &ProgramIr) -> Result<FinalIr, Failure> {
    zorn_ir::finalize(ir, None).map_err(|e| Failure::internal(format!("cannot finalize the verified program: {e}")))
}

/// Maps a build failure: generated code the C compiler rejects and unsupported profiles are compile
/// diagnostics (exit 1); an unwritable bundle destination (`E_IO`) and internal errors are exit 3.
pub fn codegen_failure(e: CodegenError) -> Failure {
    let exit = if matches!(e.code, "E_INTERNAL" | "E_IO") { EXIT_TARGET } else { EXIT_DIAGNOSTICS };
    Failure::new(exit, e.code, e.message, e.details)
}

fn require_base_project(native: Option<&NativeProject>) -> Result<(), Failure> {
    if native.is_some() {
        return Err(Failure::new(crate::output::EXIT_USAGE, "E_USAGE", "this operation does not carry native project inputs; use check, build or run on the project", json!({"reason":"native_project"})));
    }
    Ok(())
}

pub fn native_permission(allow: bool) -> Result<(), Failure> {
    if allow { return Ok(()); }
    Err(Failure::new(crate::output::EXIT_USAGE, "E_USAGE", "this project uses native code; review its binding sources and libraries, then pass --allow-native",
        json!({"reason":"native_approval_required"})))
}

fn native_signature_error(message: String) -> Failure {
    Failure::new(EXIT_DIAGNOSTICS, "E_EXTERN_SIG_MISMATCH", message, json!({"platform":"native"}))
}

pub fn standalone_platform(granted: &[String], ast: &Program) -> Result<Option<Platform>, Failure> {
    granted.iter().any(|g| g == "native").then(|| Platform::with_native(ast)).transpose().map_err(native_signature_error)
}

pub fn check_build_input(ctx: &mut Ctx, ast: Program, native: Option<&NativeProject>) -> Result<(ProgramIr, Option<Platform>), Failure> {
    if let Some(native) = native {
        crate::native_binding::lower(&native.bindings).map_err(|message| Failure::new(EXIT_DIAGNOSTICS, "E_NATIVE_BINDING", message, json!({"platform":"native"})))?;
    }
    let platform = native.map(|_| Platform::with_native(&ast)).transpose().map_err(native_signature_error)?;
    let ir = check_inner(ctx, ast, None, platform.as_ref().unwrap_or_else(|| Platform::base()))?;
    Ok((ir, platform))
}

pub fn build_file(ctx: &mut Ctx, path: &str, out_dir: &Path, allow_native: bool) -> Result<BundleReport, Failure> {
    let mut inputs = Vec::new();
    let (ast, native) = parse_build_input(ctx, path, Some(&mut inputs))?;
    if native.is_some() { native_permission(allow_native)?; }
    let (ir, platform) = check_build_input(ctx, ast, native.as_ref())?;
    if let Some((native, platform)) = native.as_ref().zip(platform.as_ref()) {
        return crate::package::build_native_project(&ir, platform, native, out_dir, inputs);
    }
    build_bundle_preserving(&ir, Platform::base(), out_dir, &BuildOptions::default(), &inputs).map_err(codegen_failure)
}

pub fn build_native(ir: &ProgramIr, platform: &Platform, native: &NativeProject, dir: &Path) -> Result<BundleReport, Failure> {
    let report = build_bundle(ir, platform, dir, &BuildOptions::default()).map_err(codegen_failure)?;
    build_native_adapter(ir, native, dir)?;
    Ok(report)
}

/// The trusted adapter for `ir`, beside the cell binary in `dir`.
pub fn build_native_adapter(ir: &ProgramIr, native: &NativeProject, dir: &Path) -> Result<PathBuf, Failure> {
    let mut adapter = zorn_codegen_c::native_adapter(ir).map_err(native_signature_error)?;
    adapter.push_str(&crate::native_binding::lower(&native.bindings).map_err(|message| Failure::new(EXIT_DIAGNOSTICS, "E_NATIVE_BINDING", message, json!({"platform":"native"})))?);
    if !native.bindings.is_empty() {
        adapter.push_str(&crate::native_binding::import_prototypes(&ir.ast).map_err(native_signature_error)?);
    }
    build_adapter(&adapter, native, dir)
}

/// A joint native patch: the verified cell patch plus its replacement adapter in `dir`.
pub fn build_native_patch(live: &Live, v: &Verified, native: &NativeProject, platform: &Platform, dir: &Path)
    -> Result<(BundleReport, PathBuf), Failure>
{
    let build = PatchBuild::new(&live.ir, &v.outcome, &v.source).map_err(codegen_failure)?;
    let adapter = build_native_adapter(&build.merged, native, dir)?;
    let report = build_patch_bundle(&build, platform, dir, &BuildOptions::default()).map_err(codegen_failure)?;
    Ok((report, adapter))
}

/// An adapter-only native apply: the unchanged program built as a patch of `base_ir_hash`, which
/// lets the host accept the replacement adapter without a code change (DESIGN.md A110).
pub fn build_native_unchanged(ir: &ProgramIr, native: &NativeProject, platform: &Platform, dir: &Path,
    base_ir_hash: &str,
) -> Result<(BundleReport, PathBuf), Failure> {
    let opts = BuildOptions { lineage: Some(Lineage { base_ir_hash: base_ir_hash.into(), migration: None }),
        ..BuildOptions::default() };
    let adapter = build_native_adapter(ir, native, dir)?;
    let report = build_bundle(ir, platform, dir, &opts).map_err(codegen_failure)?;
    Ok((report, adapter))
}

pub use crate::package::rebuild as build_package;

pub fn build(ir: &ProgramIr, out_dir: &Path) -> Result<BundleReport, Failure> {
    build_bundle(ir, Platform::base(), out_dir, &BuildOptions::default()).map_err(codegen_failure)
}

/// The facts of a bundle the result of `build`, `run` and `patch` report.
pub fn bundle_facts(report: &BundleReport) -> Value {
    json!({
        "cell_name": report.manifest.cell_name,
        "ir_hash": report.manifest.ir_hash,
        "base_ir_hash": report.manifest.base_ir_hash,
        "state_type": report.manifest.state_type,
        "state_type_hash": report.manifest.state_type_hash,
        "bundle_hash": report.bundle_hash,
        "dir": report.dir,
        "binary": report.binary,
        "manifest": report.dir.join("manifest.json"),
        "cc": report.profile.identity(),
    })
}

/// A private scratch directory for bundles that only live until the host has copied the binary
/// into its generation directory. Removed on drop.
pub struct Scratch(pub PathBuf);

static SCRATCH: AtomicU64 = AtomicU64::new(0);

impl Scratch {
    pub fn new(what: &str) -> Result<Self, Failure> {
        let base = std::path::absolute(std::env::temp_dir()).map_err(|e| Failure::io(".", "resolve", &e))?;
        Self::in_dir(what, &base)
    }

    pub fn in_dir(what: &str, base: &Path) -> Result<Self, Failure> {
        for _ in 0..100 {
            let n = SCRATCH.fetch_add(1, Ordering::Relaxed);
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
            let dir = base.join(format!("zorn-{what}-{}-{nanos}-{n}", std::process::id()));
            match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
                Ok(()) => return Ok(Scratch(dir)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(Failure::io(dir, "create", &e)),
            }
        }
        Err(Failure::new(EXIT_TARGET, "E_IO", "cannot create a private build directory", json!({"dir": base})))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

/// The running program as fetched from a host.
pub struct Live {
    pub cell_name: String,
    pub ir: ProgramIr,
    pub ir_hash: String,
    pub granted: Vec<String>,
    /// Only a standalone host's already-admitted imports, never a candidate's declarations.
    pub native_platform: Option<Platform>,
    pub generation: Value,
    /// The finalized live program, when the standalone CLI may reuse verified work for it.
    pub base: Option<Box<LiveBase>>,
}

/// Verified work for exactly the live `ir_hash` (DESIGN.md §5.6, A90).
pub struct LiveBase {
    /// The exact live `ir.json`, canonical source and manifest.
    pub ir_json: Vec<u8>,
    pub source: String,
    pub manifest: Manifest,
    /// Certificates of the units of the live program, from a complete verification.
    pub certificates: Option<Certificates>,
    /// The user's cache, where a verified candidate is recorded for the next operation.
    pub store: Option<Store>,
}

impl Live {
    pub fn platform(&self) -> &Platform {
        self.native_platform.as_ref().unwrap_or_else(|| Platform::base())
    }

    /// Checks an already parsed edit against the live platform. A native project needs a live
    /// target that was started with an adapter: a patch never installs one.
    pub fn check_ast(&self, ctx: &mut Ctx, ast: Program, native: Option<&NativeProject>) -> Result<ProgramIr, Failure> {
        if native.is_some() && self.native_platform.is_none() { require_base_project(native)?; }
        check_inner(ctx, ast, None, self.platform())
    }

    pub fn verify(&self, patch: &Patch, extra_grants: &[String]) -> PatchOutcome {
        self.verify_with(patch, extra_grants, self.platform())
    }

    /// Verifies against `platform`, which may be the candidate's registry for a joint native apply.
    pub fn verify_with(&self, patch: &Patch, extra_grants: &[String], platform: &Platform) -> PatchOutcome {
        let start = (std::env::var_os("ZORN_PHASE_TRACE").as_deref() == Some(std::ffi::OsStr::new("1")))
            .then(phase_clock).flatten();
        let outcome = if let Some(base) = &self.base {
            let patch_base = PatchBase { ir: &self.ir, ir_hash: &self.ir_hash, ir_json: &base.ir_json, source: &base.source,
                manifest: &base.manifest, certificates: base.certificates.as_ref() };
            verify_patch_with(&patch_base, true, &self.granted, extra_grants, patch, platform, &Options::default())
        } else {
            verify_patch(&self.ir, &self.granted, extra_grants, patch, platform, &Options::default())
        };
        if start.is_some() { verification_trace(start, &self.ir_hash, &outcome); }
        if let (Some(base), Some(merged), Some(certified)) = (&self.base, &outcome.merged, &outcome.certified) {
            if let Some(store) = &base.store {
                store.publish(&merged.ir_hash, &merged.ir_json, &merged.source, &merged.manifest, &certified.slots,
                    Some(&certified.certificates));
            }
        }
        outcome
    }
}

/// A verified patch.
pub struct Verified {
    pub source: String,
    pub outcome: PatchOutcome,
}

/// Reads and verifies a patch file against the live program. Verification errors are recorded
/// in `ctx` and returned as exit 1.
pub fn verify(ctx: &mut Ctx, live: &Live, path: &str, extra_grants: &[String]) -> Result<Verified, Failure> {
    let source = read_source(ctx, path)?;
    let ast = parse(ctx, &source)?;
    let patch = into_patch(ctx, ast)?;
    checked_patch(ctx, source.text, live.verify(&patch, extra_grants))
}

pub fn into_patch(ctx: &mut Ctx, ast: Program) -> Result<Patch, Failure> {
    match ast.kind {
        FileKind::Patch(p) => Ok(p),
        FileKind::Program(_) => Err(file_kind_error(ctx, &ast, "patch")),
    }
}

pub fn checked_patch(ctx: &mut Ctx, source: String, mut outcome: PatchOutcome) -> Result<Verified, Failure> {
    let errors = ctx.extend(std::mem::take(&mut outcome.diagnostics));
    if errors || outcome.merged.is_none() {
        if !errors { return Err(Failure::internal("the patch verifier returned neither a program nor an error")); }
        return Err(Failure::diagnostics(&ctx.diagnostics));
    }
    Ok(Verified { source, outcome })
}

/// The result facts of a verified patch.
pub fn verified_facts(v: &Verified, live: &Live) -> Value {
    let merged = v.outcome.merged.as_ref().expect("verified");
    json!({
        "cell_name": merged.manifest.cell_name,
        "base_ir_hash": live.ir_hash,
        "ir_hash": merged.ir_hash,
        "state_type": merged.manifest.state_type,
        "state_type_hash": merged.manifest.state_type_hash,
        "migrates": v.outcome.plan.is_some(),
        "caps": merged.manifest.caps,
    })
}

pub fn build_patch(live: &Live, v: &Verified, out_dir: &Path) -> Result<BundleReport, Failure> {
    let build = PatchBuild::new(&live.ir, &v.outcome, &v.source).map_err(codegen_failure)?;
    build_patch_bundle(&build, live.platform(), out_dir, &BuildOptions::default()).map_err(codegen_failure)
}
