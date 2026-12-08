//! The in-process compiler pipeline, split into the phases the benchmark times: cold verification
//! (parse + `zorn_check::verify_patch`), C generation (`PatchBuild::new` + `generate_patch`) and C
//! compilation (`build_patch_bundle` minus its generation share). The CLI may reuse verified work.

use std::path::{Path, PathBuf};
use std::time::Instant;

use zorn_check::{Options, Platform, verify_patch};
use zorn_codegen_c::{BuildOptions, PatchBuild, build_bundle, build_patch_bundle, build_unit, detect_profile, generate_patch};
use zorn_ir::{FinalIr, ProgramIr};
use zorn_syntax::{Diagnostic, FileKind, diag::Severity};

pub fn ms_since(t: Instant) -> f64 { t.elapsed().as_secs_f64() * 1000.0 }

fn errors(ds: &[Diagnostic]) -> Option<String> {
    let errs: Vec<String> = ds.iter().filter(|d| d.severity == Severity::Error)
        .map(|d| format!("{} at {}:{}: {}", d.code, d.span.line, d.span.col, d.message)).collect();
    if errs.is_empty() { None } else { Some(errs.join("; ")) }
}

/// A verified program: the IR as the CLI sees a live program (decoded from its canonical
/// `ir.json`) and its finalized form (hashes, manifest).
#[derive(Clone)]
pub struct Prog {
    pub ir: ProgramIr,
    ir_hash: String,
    /// (type hash, type name, size, align) of the manifest.
    types: Vec<(String, String, u32, u32)>,
}

impl Prog {
    fn from_final(fin: &FinalIr) -> Result<Prog, String> {
        let ir = zorn_ir::parse(&fin.ir_json).map_err(|e| format!("cannot decode ir.json: {e}"))?;
        let types = fin.manifest.types.iter().map(|(h, t)| (h.clone(), t.name.clone(), t.size, t.align)).collect();
        Ok(Prog { ir, ir_hash: fin.ir_hash.clone(), types })
    }

    pub fn ir_hash(&self) -> &str { &self.ir_hash }

    pub fn type_hash(&self, name: &str) -> Result<String, String> {
        self.types.iter().find(|(_, t, _, _)| t == name).map(|(h, ..)| h.clone())
            .ok_or_else(|| format!("type {name} not in the manifest"))
    }

    /// (size, align) of a type, from the manifest.
    pub fn layout(&self, name: &str) -> Result<(u64, u64), String> {
        self.types.iter().find(|(_, t, _, _)| t == name).map(|&(_, _, size, align)| (size as u64, align as u64))
            .ok_or_else(|| format!("type {name} not in the manifest"))
    }
}

/// Parses, lowers and verifies a complete program.
pub fn program(source: &str, label: &str) -> Result<(Prog, ProgramIr), String> {
    let (ast, ds) = zorn_syntax::parse_program(source.as_bytes(), label);
    checked_program(ast, ds, label)
}

/// Compose the real u64 specialization of the text map into a benchmark program.
pub fn program_with_textmap(source: &str, label: &str) -> Result<(Prog, ProgramIr), String> {
    use zorn_syntax::{Primitive, ProjectUnit, TypeKind};
    let units = [
        ProjectUnit { name: None, members: vec![(label.into(), source.as_bytes().to_vec())],
            libraries: vec![1], commands: false, element_type: None },
        ProjectUnit { name: Some("textmap".into()),
            members: vec![("stdlib/textmap/map.zorn".into(), include_bytes!("../../../stdlib/textmap/map.zorn").to_vec())],
            libraries: vec![], commands: false, element_type: Some(TypeKind::Primitive(Primitive::U64)) },
    ];
    let (ast, ds) = zorn_syntax::parse_modules(&units, 0);
    checked_program(ast, ds, label)
}

fn checked_program(ast: Option<zorn_syntax::Program>, ds: Vec<Diagnostic>, label: &str) -> Result<(Prog, ProgramIr), String> {
    if let Some(e) = errors(&ds) { return Err(format!("{label}: {e}")); }
    let ast = ast.ok_or_else(|| format!("{label}: no program"))?;
    let (mut ir, ds) = zorn_ir::lower(ast);
    if let Some(e) = errors(&ds) { return Err(format!("{label}: {e}")); }
    let ds = zorn_check::check_program(&mut ir, Platform::base(), &Options::default());
    if let Some(e) = errors(&ds) { return Err(format!("{label}: {e}")); }
    let fin = zorn_ir::finalize(&ir, None).map_err(|e| format!("{label}: finalize: {e}"))?;
    Ok((Prog::from_final(&fin)?, ir))
}

/// Builds the program bundle a host is started from.
pub fn program_bundle(checked: &ProgramIr, out_dir: &Path) -> Result<PathBuf, String> {
    build_bundle(checked, Platform::base(), out_dir, &BuildOptions::default()).map_err(|e| format!("{}: {}", e.code, e.message))?;
    Ok(out_dir.to_path_buf())
}

/// The target triple of the C compiler the builder uses (`$CC`, else `cc`), detected once so that
/// the generation phase does not include a compiler invocation.
pub fn triple() -> Result<String, String> {
    let cc = std::env::var("CC").ok().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "cc".into());
    let cc: Vec<String> = cc.split_whitespace().map(String::from).collect();
    detect_profile(&cc).map(|p| p.target.triple).map_err(|e| format!("{}: {}", e.code, e.message))
}

/// A verified and compiled patch, with the phase times of producing it.
pub struct Built {
    pub so: PathBuf,
    pub ir_hash: String,
    pub base_ir_hash: String,
    pub migrates: bool,
    pub merged: Prog,
    pub verify_ms: f64,
    pub generate_ms: f64,
    pub compile_ms: f64,
}

fn verify(live: &Prog, granted: &[String], text: &str) -> Result<zorn_check::PatchOutcome, String> {
    let (ast, ds) = zorn_syntax::parse_program(text.as_bytes(), "<patch>");
    if let Some(e) = errors(&ds) { return Err(format!("patch: {e}\n{text}")); }
    let patch = match ast.map(|a| a.kind) {
        Some(FileKind::Patch(p)) => p,
        _ => return Err("patch: not a patch file".into()),
    };
    let outcome = verify_patch(&live.ir, granted, &[], &patch, Platform::base(), &Options::default());
    if let Some(e) = errors(&outcome.diagnostics) { return Err(format!("patch verification: {e}\n{text}")); }
    if outcome.merged.is_none() { return Err("the verifier returned no program".into()); }
    Ok(outcome)
}

/// Verifies a patch only; returns the merged program.
pub fn verify_only(live: &Prog, granted: &[String], text: &str) -> Result<Prog, String> {
    Prog::from_final(verify(live, granted, text)?.merged.as_ref().expect("checked"))
}

pub fn build_patch(live: &Prog, granted: &[String], text: &str, triple: &str, out_dir: &Path) -> Result<Built, String> {
    let t = Instant::now();
    let outcome = verify(live, granted, text)?;
    let verify_ms = ms_since(t);
    let merged = Prog::from_final(outcome.merged.as_ref().expect("checked"))?;

    let t = Instant::now();
    let build = PatchBuild::new(&live.ir, &outcome, text).map_err(|e| format!("{}: {}", e.code, e.message))?;
    let generated = generate_patch(&build, Platform::base(), triple).map_err(|e| format!("{}: {}", e.code, e.message))?;
    let generate_ms = ms_since(t);
    std::hint::black_box(&generated);

    let t = Instant::now();
    let report = build_patch_bundle(&build, Platform::base(), out_dir, &BuildOptions::default())
        .map_err(|e| format!("{}: {} {}", e.code, e.message, e.details))?;
    let compile_ms = (ms_since(t) - generate_ms).max(0.0);
    if report.generated.c_source != generated.c_source { return Err("patch generation is not deterministic".into()); }
    if report.manifest.ir_hash != merged.ir_hash { return Err("the bundle's ir_hash differs from the verified program's".into()); }

    Ok(Built { so: report.binary, ir_hash: merged.ir_hash.clone(), base_ir_hash: live.ir_hash().to_string(),
        migrates: outcome.plan.is_some(), merged, verify_ms, generate_ms, compile_ms })
}

/// Builds an `eval` (`exec == None`) or `exec` unit against the live program; returns the `.so`.
pub fn build_repl_unit(live: &Prog, source: &str, exec: bool, out_dir: &Path) -> Result<PathBuf, String> {
    let checked = if exec { zorn_check::check_exec(&live.ir, source, None) } else { zorn_check::check_eval(&live.ir, source) };
    let unit = checked.map_err(|ds| errors(&ds).unwrap_or_else(|| "unit check failed".into()))?;
    let report = build_unit(&live.ir, &unit, Platform::base(), out_dir, &BuildOptions::default())
        .map_err(|e| format!("{}: {}", e.code, e.message))?;
    Ok(report.so_path)
}
