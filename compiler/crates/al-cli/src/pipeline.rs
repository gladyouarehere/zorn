//! The compiler pipeline shared by the offline commands and by `run`, `verify` and `patch`:
//! read, parse, lower, verify, finalize and build.

use std::collections::HashMap;
use std::fs::{File, Metadata};
use std::io::Read;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use al_check::{Certificates, Options, PatchBase, PatchOutcome, Platform, verify_patch, verify_patch_with};
use al_codegen_c::{BuildOptions, BundleReport, CodegenError, PatchBuild, build_bundle, build_bundle_preserving, build_patch_bundle, copy_atomic, write_atomic};
use al_ir::{FinalIr, Manifest, ProgramIr};
use al_syntax::{Diagnostic, FileKind, Patch, Program, diag::Severity};
use serde_json::{Value, json};

use crate::output::{Ctx, EXIT_DIAGNOSTICS, EXIT_TARGET, Failure};
use crate::project_input::{self, InputBudget, Project};
use crate::reuse_store::Store;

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
    parsed(ctx, al_syntax::parse_program(bytes, label))
}

fn parsed(ctx: &mut Ctx, (ast, diagnostics): (Option<Program>, Vec<Diagnostic>)) -> Result<Program, Failure> {
    let errors = ctx.extend(diagnostics);
    match ast {
        Some(ast) if !errors => Ok(ast),
        _ => Err(Failure::diagnostics(&ctx.diagnostics)),
    }
}

pub fn is_project(path: &str) -> bool { path.trim_end_matches('/').ends_with(".alproj") }

/// A project always contains program declarations. A single file may also be a standalone patch.
pub fn parse_file(ctx: &mut Ctx, path: &str) -> Result<Program, Failure> {
    parse_input(ctx, path, None)
}

fn parse_input(ctx: &mut Ctx, path: &str, mut inputs: Option<&mut Vec<(PathBuf, Metadata)>>) -> Result<Program, Failure> {
    if !is_project(path) {
        let src = read_source_recorded(ctx, path, PathBuf::from(path), inputs)?;
        return parse(ctx, &src);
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
    let result = al_syntax::parse_modules(&units, 0);
    if !ctx.json {
        // Keep the original text for subsequent diagnostics without cloning valid UTF-8 members.
        for (label, bytes) in units.into_iter().flat_map(|unit| unit.members) {
            ctx.sources.try_reserve(1).map_err(|e| project_input::allocation(&label, e))?;
            let source = String::from_utf8(bytes)
                .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
            ctx.sources.insert(label, source);
        }
    }
    parsed(ctx, result)
}

/// The program and every library it imports compose into one program (DESIGN.md §10.6.6); unit 0
/// is the program.
pub fn parse_project(ctx: &mut Ctx, project: &Project) -> Result<Program, Failure> {
    let result = al_syntax::parse_modules(&project.units, 0);
    if !ctx.json {
        ctx.sources.extend(project.units.iter().flat_map(|unit| unit.members.iter())
            .map(|(label, bytes)| (label.clone(), String::from_utf8_lossy(bytes).into_owned())));
    }
    parsed(ctx, result)
}

fn file_kind_error(ctx: &mut Ctx, ast: &Program, expected: &str) -> Failure {
    let span = ast.span.clone();
    let message = if expected == "program" { "Expected a complete program, not a patch" } else { "Expected a patch, not a program" };
    ctx.extend([al_syntax::Diagnostic {
        code: "E_FILE_KIND", severity: al_syntax::diag::Severity::Error, message: message.into(), span,
        details: json!({"expected": expected}), fixes: Vec::new(),
    }]);
    Failure::diagnostics(&ctx.diagnostics)
}

/// Lowers and verifies a complete program. On success the IR is elaborated (ready to build).
pub fn check(ctx: &mut Ctx, ast: Program) -> Result<ProgramIr, Failure> {
    if !matches!(ast.kind, FileKind::Program(_)) { return Err(file_kind_error(ctx, &ast, "program")); }
    let (mut ir, mut diagnostics) = al_ir::lower(ast);
    if !diagnostics.iter().any(|d| d.severity == Severity::Error) {
        diagnostics.extend(al_check::check_program(&mut ir, Platform::base(), &Options::default()));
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
    al_ir::finalize(ir, None).map_err(|e| Failure::internal(format!("cannot finalize the verified program: {e}")))
}

/// Maps a build failure: generated code the C compiler rejects and unsupported profiles are compile
/// diagnostics (exit 1); an unwritable bundle destination (`E_IO`) and internal errors are exit 3.
pub fn codegen_failure(e: CodegenError) -> Failure {
    let exit = if matches!(e.code, "E_INTERNAL" | "E_IO") { EXIT_TARGET } else { EXIT_DIAGNOSTICS };
    Failure::new(exit, e.code, e.message, e.details)
}

/// Check a complete program and record the input files for a later output-alias check.
pub fn check_file_recorded(ctx: &mut Ctx, path: &str, inputs: &mut Vec<(PathBuf, Metadata)>) -> Result<ProgramIr, Failure> {
    let ast = parse_input(ctx, path, Some(inputs))?;
    check(ctx, ast)
}

pub fn build_file(ctx: &mut Ctx, path: &str, out_dir: &Path) -> Result<BundleReport, Failure> {
    let mut inputs = Vec::new();
    let ir = check_file_recorded(ctx, path, &mut inputs)?;
    build_bundle_preserving(&ir, Platform::base(), out_dir, &BuildOptions::default(), &inputs).map_err(codegen_failure)
}

/// Rebuild the program of a package from its recorded inputs (DESIGN.md §10.6.9).
pub fn build_package(ctx: &mut Ctx, dir: &Path, out_dir: &Path) -> Result<BundleReport, Failure> {
    let parent = out_dir.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let resolved = match out_dir.canonicalize() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && out_dir.file_name().is_some() =>
            parent.canonicalize().map(|p| p.join(out_dir.file_name().unwrap())),
        result => result,
    }.map_err(|e| Failure::io(out_dir, "resolve rebuild destination", &e))?;
    if resolved.starts_with(dir.canonicalize().map_err(|e| Failure::io(dir, "resolve package", &e))?) {
        return Err(Failure::usage(format!("{} is the package or lies inside it; build it elsewhere", out_dir.display()),
            "agentlang build <package> [-o out.albundle]"));
    }
    let (package, project) = crate::package::read(dir)?;
    let original = crate::package::bundle_manifest(dir)?;
    package.verify_hashes(dir, &original.ir_hash, original.bundle_hash.as_deref().unwrap_or(""))?;
    let ast = parse_project(ctx, &project)?;
    let ir = check(ctx, ast)?;
    package.verify_run_once(dir, al_ir::is_run_once(&ir.ast))?;
    package.verify_hashes(dir, &finalize(&ir)?.ir_hash, &package.bundle_hash)?;
    let scratch = Scratch::new("package-build")?;
    let mut report = build(&ir, &scratch.0)?;
    let same_profile = original.compiler_version == report.manifest.compiler_version
        && original.target == report.manifest.target && original.build == report.manifest.build;
    let bundle_hash = if same_profile { &report.bundle_hash } else { &package.bundle_hash };
    package.verify_hashes(dir, &report.manifest.ir_hash, bundle_hash)?;
    let manifest_path = scratch.0.join("manifest.json");
    let manifest = std::fs::read(&manifest_path).map_err(|e| Failure::io(&manifest_path, "read", &e))?;
    std::fs::create_dir_all(out_dir).map_err(|e| Failure::io(out_dir, "create", &e))?;
    for (name, bytes) in [
        ("generated.c", report.generated.c_source.as_bytes()),
        ("agentlang_rt.h", al_codegen_c::RT_HEADER.as_bytes()),
        ("ir.json", report.generated.ir_json.as_slice()),
        ("source.al", report.generated.source.as_bytes()),
    ] {
        let path = out_dir.join(name);
        write_atomic(&path, bytes).map_err(|e| Failure::io(&path, "write", &e))?;
    }
    let binary = out_dir.join(report.binary.file_name().unwrap());
    copy_atomic(&report.binary, &binary).map_err(|e| Failure::io(&binary, "write", &e))?;
    let path = out_dir.join("manifest.json");
    write_atomic(&path, &manifest).map_err(|e| Failure::io(&path, "write", &e))?;
    report.dir = out_dir.to_path_buf();
    report.binary = binary;
    Ok(report)
}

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
            let dir = base.join(format!("agentlang-{what}-{}-{nanos}-{n}", std::process::id()));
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
    pub fn verify(&self, patch: &Patch, extra_grants: &[String]) -> PatchOutcome {
        let Some(base) = &self.base else {
            return verify_patch(&self.ir, &self.granted, extra_grants, patch, Platform::base(), &Options::default());
        };
        let patch_base = PatchBase { ir: &self.ir, ir_hash: &self.ir_hash, ir_json: &base.ir_json, source: &base.source,
            manifest: &base.manifest, certificates: base.certificates.as_ref() };
        let outcome = verify_patch_with(&patch_base, true, &self.granted, extra_grants, patch, Platform::base(), &Options::default());
        if let (Some(store), Some(merged), Some(certified)) = (&base.store, &outcome.merged, &outcome.certified) {
            store.publish(&merged.ir_hash, &merged.ir_json, &merged.source, &merged.manifest, &certified.slots,
                Some(&certified.certificates));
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
    build_patch_bundle(&build, Platform::base(), out_dir, &BuildOptions::default()).map_err(codegen_failure)
}
