//! Emit verified C for the private benchmark harness. No loadable bundle is published.

use std::{env, fs, path::Path, process::ExitCode};

use zorn_check::{Options, Platform, check_program};
use zorn_codegen_c::{GenOptions, RT_HEADER, generate};
use zorn_syntax::{Diagnostic, diag::Severity};
use serde_json::json;

fn check_errors(diagnostics: &[Diagnostic]) -> Result<(), String> {
    let errors: Vec<_> = diagnostics.iter().filter(|d| d.severity == Severity::Error)
        .map(|d| format!("{} at {}:{}: {}", d.code, d.span.line, d.span.col, d.message))
        .collect();
    if errors.is_empty() { Ok(()) } else { Err(errors.join("\n")) }
}

fn run() -> Result<(), String> {
    let args: Vec<_> = env::args().skip(1).collect();
    let [source, directory] = args.as_slice() else {
        return Err("usage: zorn-bench-fixture SOURCE.zorn DIRECTORY".into());
    };
    let triple = match (env::consts::OS, env::consts::ARCH) {
        ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
        ("linux", "aarch64") => "aarch64-unknown-linux-gnu",
        _ => return Err("unsupported benchmark architecture".into()),
    };
    let bytes = fs::read(source).map_err(|e| e.to_string())?;
    let (ast, diagnostics) = zorn_syntax::parse_program(&bytes, source);
    check_errors(&diagnostics)?;
    let (mut ir, diagnostics) = zorn_ir::lower(ast.ok_or("no parsed program")?);
    check_errors(&diagnostics)?;
    let platform = Platform::base();
    check_errors(&check_program(&mut ir, platform, &Options::default()))?;
    let generated = generate(&ir, &GenOptions { platform, lineage: None, triple })
        .map_err(|e| e.to_string())?;

    let out = Path::new(directory);
    fs::create_dir_all(out).map_err(|e| e.to_string())?;
    fs::write(out.join("generated.c"), generated.c_source).map_err(|e| e.to_string())?;
    fs::write(out.join("zorn_rt.h"), RT_HEADER).map_err(|e| e.to_string())?;
    println!("{}", json!({"ir_hash": generated.ir_hash, "triple": triple}));
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("zorn-bench-fixture: {error}");
            ExitCode::FAILURE
        }
    }
}
