//! Cold versus warm patch verification for `tests/projects/incremental-proof/measure.py`
//! (DESIGN.md §5.6, A90). This is a measurement harness, not a CLI API.
//!
//! Usage: `reuse_bench BASE_CONFIG EDITED_CONFIG PAIRS`. Both configs use the scaling benchmark's
//! format (bench/compiler_scaling.py). The base is composed, checked and finalized once, then
//! decoded and verified again as the CLI does when it first fetches a live program; that seeds
//! the certificates. Each measured verification runs in a fresh fork of that prepared process,
//! from the same base, alternating which of the pair runs first. A sample's peak RSS includes
//! the inherited prepared input (Linux resets the high-water mark at fork).
use std::fs;
use std::io::{self, Write};
use std::time::Instant;

use zorn_check::{Options, PatchBase, PatchOutcome, Platform, check_program, check_program_reusing, verify_patch, verify_patch_with};
use zorn_syntax::{FileKind, ProjectUnit, diag::Severity};
use serde_json::{Value, json};

fn units(config: &Value) -> Result<Vec<ProjectUnit>, String> {
    config["units"].as_array().ok_or("missing units")?.iter().map(|unit| {
        let members = unit["members"].as_array().ok_or("missing members")?.iter().map(|p| {
            let path = p.as_str().ok_or("invalid member path")?;
            Ok((path.to_owned(), fs::read(path).map_err(|e| format!("{path}: {e}"))?))
        }).collect::<Result<Vec<_>, String>>()?;
        let element_type = match unit["element_type"].as_str() {
            Some(s) => Some(zorn_syntax::parse_type(s, "<element_type>").0.ok_or("invalid element type")?.kind),
            None => None,
        };
        Ok(ProjectUnit { name: unit["name"].as_str().map(str::to_owned), members,
            libraries: unit["libraries"].as_array().ok_or("missing libraries")?.iter()
                .map(|i| i.as_u64().map(|i| i as usize).ok_or("invalid library index")).collect::<Result<_, _>>()?,
            commands: false, element_type })
    }).collect()
}

fn checked(config: &Value) -> Result<zorn_ir::FinalIr, String> {
    let (ast, ds) = zorn_syntax::parse_modules(&units(config)?, 0);
    if let Some(d) = ds.iter().find(|d| d.severity == Severity::Error) { return Err(d.message.clone()); }
    let (mut ir, ds) = zorn_ir::lower(ast.ok_or("no program")?);
    if let Some(d) = ds.first() { return Err(d.message.clone()); }
    let ds = check_program(&mut ir, Platform::base(), &Options::default());
    if let Some(d) = ds.iter().find(|d| d.severity == Severity::Error) { return Err(d.message.clone()); }
    zorn_ir::finalize(&ir, None)
}

fn sample(label: &str, pair: usize, expected: &str, verify: impl FnOnce() -> PatchOutcome) -> Result<(), String> {
    io::stdout().flush().map_err(|e| e.to_string())?;
    // The harness has not started any threads; the child exits right after the operation.
    let pid = unsafe { libc::fork() };
    if pid < 0 { return Err(io::Error::last_os_error().to_string()); }
    if pid == 0 {
        let start = Instant::now();
        let outcome = verify();
        let elapsed_ns = start.elapsed().as_nanos();
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
        let errors: Vec<_> = outcome.diagnostics.iter().filter(|d| d.severity == Severity::Error).map(|d| d.code).collect();
        let hash = outcome.merged.as_ref().map(|m| m.ir_hash.as_str());
        let ok = errors.is_empty() && hash == Some(expected);
        println!("{}", json!({"mode": label, "pair": pair, "elapsed_ns": elapsed_ns, "peak_rss_kib": usage.ru_maxrss,
            "ir_hash": hash, "errors": errors, "reuse": outcome.reuse}));
        let _ = io::stdout().flush();
        unsafe { libc::_exit(if ok { 0 } else { 1 }) }
    }
    let mut status = 0;
    if unsafe { libc::waitpid(pid, &mut status, 0) } != pid { return Err(io::Error::last_os_error().to_string()); }
    if !libc::WIFEXITED(status) || libc::WEXITSTATUS(status) != 0 { return Err(format!("{label} sample {pair} failed")); }
    Ok(())
}

fn run() -> Result<(), String> {
    let args: Vec<_> = std::env::args().collect();
    let [_, base_config, edited_config, pairs] = &args[..] else { return Err("usage: reuse_bench BASE_CONFIG EDITED_CONFIG PAIRS".into()) };
    let read = |p: &str| -> Result<Value, String> { serde_json::from_slice(&fs::read(p).map_err(|e| e.to_string())?).map_err(|e| e.to_string()) };
    let (base_config, edited_config) = (read(base_config)?, read(edited_config)?);
    let pairs: usize = pairs.parse().map_err(|_| "PAIRS must be a number")?;
    let fin = checked(&base_config)?;
    // The independently composed edited project is the oracle for the merged program.
    let expected = checked(&edited_config)?.ir_hash;
    let base = zorn_ir::parse(&fin.ir_json)?;
    let mut seeded = base.clone();
    let (ds, certificates, _) = check_program_reusing(&mut seeded, Platform::base(), &Options::default(), None);
    if ds.iter().any(|d| d.severity == Severity::Error) { return Err("the base does not verify".into()); }
    drop(seeded);
    let text = base_config["patch"].as_str().ok_or("missing patch")?.replace("#BASE#", &fin.ir_hash);
    let (parsed, _) = zorn_syntax::parse_program(text.as_bytes(), "<patch>");
    let Some(FileKind::Patch(patch)) = parsed.map(|p| p.kind) else { return Err("expected a patch".into()) };
    let callers = fin.source.matches("m0::work_0(").count() - 1;
    let patch_base = PatchBase { ir: &base, ir_hash: &fin.ir_hash, ir_json: &fin.ir_json, source: &fin.source,
        manifest: &fin.manifest, certificates: Some(&certificates) };
    let cold = || verify_patch(&base, &[], &[], &patch, Platform::base(), &Options::default());
    let warm = || verify_patch_with(&patch_base, true, &[], &[], &patch, Platform::base(), &Options::default());
    for pair in 0..pairs {
        if pair % 2 == 0 {
            sample("cold", pair, &expected, cold)?;
            sample("warm", pair, &expected, warm)?;
        } else {
            sample("warm", pair, &expected, warm)?;
            sample("cold", pair, &expected, cold)?;
        }
    }
    println!("{}", json!({"base_ir_hash": fin.ir_hash, "edited_ir_hash": expected, "functions": fin.manifest.functions.len(),
        "certificates": certificates.units.len(), "edited_definition": "m0::work_0", "direct_call_sites": callers,
        "ir_json_bytes": fin.ir_json.len()}));
    Ok(())
}

fn main() {
    if let Err(e) = run() { eprintln!("reuse_bench: {e}"); std::process::exit(1); }
}
