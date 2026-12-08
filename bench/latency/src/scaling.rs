//! Isolated compiler stages for bench/check_scaling.py. This is a benchmark, not a CLI API.
//!
//! Each timed operation runs in a fork of the prepared, single-threaded process. Linux resets
//! the child's high-water mark at fork, so its RSS includes the required input structures but
//! not peaks reached while preparing earlier stages. A child compiler's peak is reported
//! separately; neither value claims to be the sum of a process tree's simultaneous RSS.

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::Command;
use std::time::Instant;

use zorn_check::{Options, Platform, verify_patch};
use zorn_codegen_c::{BuildOptions, GenOptions, PatchBuild, RT_HEADER, build_patch_bundle, detect_profile, generate, generate_patch};
use zorn_syntax::{Diagnostic, FileKind, ProjectUnit, diag::Severity};
use serde_json::{Value, json};

fn errors(diagnostics: &[Diagnostic]) -> Result<(), String> {
    let errors: Vec<_> = diagnostics.iter().filter(|d| d.severity == Severity::Error)
        .map(|d| format!("{} at {}:{}: {}", d.code, d.span.line, d.span.col, d.message)).collect();
    if errors.is_empty() { Ok(()) } else { Err(errors.join("; ")) }
}

fn measure(name: &str, operation: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    io::stdout().flush().map_err(|e| e.to_string())?;
    // The harness has not started any threads. The child exits immediately after the operation.
    let pid = unsafe { libc::fork() };
    if pid < 0 { return Err(io::Error::last_os_error().to_string()); }
    if pid == 0 {
        let start = Instant::now();
        let result = operation();
        let elapsed_ns = start.elapsed().as_nanos();
        let mut own: libc::rusage = unsafe { std::mem::zeroed() };
        let mut children: libc::rusage = unsafe { std::mem::zeroed() };
        let ok = unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut own) == 0
            && libc::getrusage(libc::RUSAGE_CHILDREN, &mut children) == 0 };
        let record = json!({"stage": name, "elapsed_ns": elapsed_ns,
            "self_peak_rss_kib": own.ru_maxrss, "child_peak_rss_kib": children.ru_maxrss,
            "error": result.as_ref().err()});
        println!("{record}");
        let _ = io::stdout().flush();
        unsafe { libc::_exit(if result.is_ok() && ok { 0 } else { 1 }) }
    }
    let mut status = 0;
    if unsafe { libc::waitpid(pid, &mut status, 0) } != pid { return Err(io::Error::last_os_error().to_string()); }
    if !libc::WIFEXITED(status) || libc::WEXITSTATUS(status) != 0 {
        return Err(format!("stage {name} failed (wait status {status})"));
    }
    Ok(())
}

fn units(config: &Value) -> Result<Vec<ProjectUnit>, String> {
    config["units"].as_array().ok_or("missing units")?.iter().map(|unit| {
        let members = unit["members"].as_array().ok_or("missing members")?.iter().map(|p| {
            let path = p.as_str().ok_or("invalid member path")?;
            Ok((path.to_owned(), fs::read(path).map_err(|e| format!("{path}: {e}"))?))
        }).collect::<Result<Vec<_>, String>>()?;
        let element_type = match unit["element_type"].as_str() {
            Some(s) => {
                let (ty, ds) = zorn_syntax::parse_type(s, "<element_type>");
                errors(&ds)?;
                Some(ty.ok_or("invalid element type")?.kind)
            },
            None => None,
        };
        Ok(ProjectUnit { name: unit["name"].as_str().map(str::to_owned), members,
            libraries: unit["libraries"].as_array().ok_or("missing libraries")?.iter()
                .map(|i| i.as_u64().ok_or("invalid library index").map(|i| i as usize))
                .collect::<Result<_, _>>()?, commands: false, element_type })
    }).collect()
}

fn parse(units: &[ProjectUnit]) -> Result<zorn_syntax::Program, String> {
    let (ast, ds) = zorn_syntax::parse_modules(units, 0);
    errors(&ds)?;
    ast.ok_or_else(|| "module composition produced no program".into())
}

fn lower(ast: zorn_syntax::Program) -> Result<zorn_ir::ProgramIr, String> {
    let (ir, ds) = zorn_ir::lower(ast);
    errors(&ds)?;
    Ok(ir)
}

fn check(ir: &mut zorn_ir::ProgramIr) -> Result<(), String> {
    errors(&zorn_check::check_program(ir, Platform::base(), &Options::default()))
}

fn patch_ir(base: &zorn_ir::ProgramIr, patch: &zorn_syntax::Node<zorn_syntax::PatchDecl>, expected: &str)
    -> Result<zorn_check::PatchOutcome, String>
{
    let outcome = verify_patch(base, &[], &[], patch, Platform::base(), &Options::default());
    errors(&outcome.diagnostics)?;
    let merged = outcome.merged.as_ref().ok_or("no merged program")?;
    if merged.ir_hash != expected || outcome.plan.is_some() {
        return Err(format!("unexpected patch hash or migration: {}", merged.ir_hash));
    }
    Ok(outcome)
}

fn run() -> Result<(), String> {
    let args: Vec<_> = std::env::args().collect();
    if args.len() != 4 { return Err("usage: zorn-bench-scaling CONFIG EXPECTED_EDITED_IR OUT_DIR".into()); }
    let config: Value = serde_json::from_slice(&fs::read(&args[1]).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    let units = units(&config)?;
    let out = Path::new(&args[3]);
    fs::create_dir_all(out).map_err(|e| e.to_string())?;
    let cc = std::env::var("CC").unwrap_or_else(|_| "cc".into());
    let cc: Vec<String> = cc.split_whitespace().map(str::to_owned).collect();
    let profile = detect_profile(&cc).map_err(|e| e.to_string())?;
    if !profile.args.is_empty() { return Err("benchmark requires a C compiler without extra arguments".into()); }
    let platform = Platform::base();
    let gen_options = GenOptions { platform, lineage: None, triple: &profile.target.triple };

    measure("zorn-syntax", || { parse(&units).map(|_| ()) })?;
    let ast = parse(&units)?;
    measure("zorn-ir-lower", || { lower(ast).map(|_| ()) })?;
    // The consuming lowering operation ran in the child. Prepare it again for checking.
    let mut ir = lower(parse(&units)?)?;
    // The child mutates its copy-on-write IR; the parent's input stays unchecked.
    measure("zorn-check", || check(&mut ir))?;
    check(&mut ir)?;
    measure("zorn-ir-finalize", || zorn_ir::finalize(&ir, None).map(|_| ()).map_err(|e| e.to_string()))?;
    let fin = zorn_ir::finalize(&ir, None).map_err(|e| e.to_string())?;
    measure("zorn-codegen-c", || generate(&ir, &gen_options).map(|_| ()).map_err(|e| e.to_string()))?;
    let generated = generate(&ir, &gen_options).map_err(|e| e.to_string())?;
    if generated.manifest.ir_hash != fin.ir_hash { return Err("base IR hash changed in codegen".into()); }
    fs::write(out.join("generated.c"), &generated.c_source).map_err(|e| e.to_string())?;
    fs::write(out.join("zorn_rt.h"), RT_HEADER).map_err(|e| e.to_string())?;
    let generated_c_bytes = generated.c_source.len();
    drop(generated);
    measure("c-backend", || {
        let result = Command::new(&profile.cc[0]).args(&profile.cc[1..])
            .args(["-std=c17", "-O2", "-fPIC", "-shared", "-fvisibility=hidden", "-fno-strict-aliasing",
                "-ffp-contract=off", "-Wall", "-Wextra", "-Wpedantic", "-Werror", "-fstack-usage",
                "-I.", "generated.c", "-o", "generated.so"]).current_dir(out).output().map_err(|e| e.to_string())?;
        if result.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&result.stderr).into_owned()) }
    })?;
    let base = zorn_ir::parse(&fin.ir_json).map_err(|e| e.to_string())?;
    let base_ir_hash = fin.ir_hash.clone();
    drop(fin);
    drop(ir);
    let text = config["patch"].as_str().ok_or("missing patch")?.replace("#BASE#", &base_ir_hash);
    let (parsed, ds) = zorn_syntax::parse_program(text.as_bytes(), "<patch>");
    errors(&ds)?;
    let patch = match parsed.map(|p| p.kind) {
        Some(FileKind::Patch(patch)) => patch,
        _ => return Err("expected a patch".into()),
    };
    measure("zorn-patch", || patch_ir(&base, &patch, &args[2]).map(|_| ()))?;
    let outcome = patch_ir(&base, &patch, &args[2])?;
    measure("patch-codegen", || {
        let build = PatchBuild::new(&base, &outcome, &text).map_err(|e| e.to_string())?;
        generate_patch(&build, platform, &profile.target.triple).map(|_| ()).map_err(|e| e.to_string())
    })?;
    drop(outcome);
    measure("patch-check-codegen-compile", || {
        let checked = patch_ir(&base, &patch, &args[2])?;
        let build = PatchBuild::new(&base, &checked, &text).map_err(|e| e.to_string())?;
        let report = build_patch_bundle(&build, platform, &out.join("patch.zornbundle"), &BuildOptions::default())
            .map_err(|e| format!("{e}: {}", e.details))?;
        if report.manifest.ir_hash != args[2] || report.manifest.base_ir_hash.as_deref() != Some(&base_ir_hash) {
            return Err("patch bundle lineage or IR hash mismatch".into());
        }
        Ok(())
    })?;
    println!("{}", json!({"base_ir_hash": base_ir_hash, "edited_ir_hash": args[2],
        "generated_c_bytes": generated_c_bytes, "cc": profile.identity()}));
    Ok(())
}

fn main() {
    if let Err(error) = run() { eprintln!("zorn-bench-scaling: {error}"); std::process::exit(1); }
}
