//! The annotated corpus under `tests/conformance/{syntax,check}` as an executable oracle.
use std::{fs, path::{Path, PathBuf}};

use zorn_check::{Options, Platform, check_program};
use zorn_syntax::{Diagnostic, diag::Severity, parse_program};

fn corpus(dir: &str) -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/conformance").join(dir);
    let mut files: Vec<_> = fs::read_dir(&root).unwrap_or_else(|e| panic!("{}: {e}", root.display()))
        .map(|entry| entry.unwrap().path()).filter(|path| path.extension().is_some_and(|ext| ext == "zorn")).collect();
    files.sort();
    assert!(!files.is_empty(), "empty corpus {dir}");
    files
}

/// Parse, lower and check a source the way the compiler pipeline does: parse errors stop it.
/// `syntax/` cases are parser cases ("pass" means parses, not type-checks), so they stop there.
fn diagnostics(source: &str, file: &str, check: bool) -> Vec<Diagnostic> {
    let (program, mut diagnostics) = parse_program(source, file);
    let Some(program) = program.filter(|_| check) else { return diagnostics };
    let (mut ir, lowered) = zorn_ir::lower(program);
    diagnostics.extend(lowered);
    if check { diagnostics.extend(check_program(&mut ir, Platform::base(), &Options::default())); }
    diagnostics.sort_by_key(|d| d.span.start);
    diagnostics
}

fn render(d: &Diagnostic) -> String { format!("{} @ {}:{}", d.code, d.span.line, d.span.col) }

fn run(dir: &str, check: bool) -> (Vec<String>, Vec<String>) {
    let mut failures = Vec::new();
    let mut unspecified = Vec::new();
    for path in corpus(dir) {
        let file = path.to_str().unwrap();
        let source = fs::read_to_string(&path).unwrap();
        let expected: Vec<_> = source.lines().filter_map(|line| line.strip_prefix("//! expect: ")).collect();
        assert!(!expected.is_empty(), "{file}: missing annotation");
        if let Some(question) = expected.iter().find_map(|a| a.strip_prefix("UNSPECIFIED ")) {
            assert_eq!(expected.len(), 1, "{file}: mixed expectations");
            // Still run it: an open question must not crash the checker.
            diagnostics(&source, file, check);
            unspecified.push(format!("{file}: {question}"));
            continue;
        }
        let found = diagnostics(&source, file, check);
        let errors: Vec<_> = found.iter().filter(|d| d.severity == Severity::Error).map(render).collect();
        let pass = dir.ends_with("pass");
        let ok = if pass {
            let warnings: Vec<_> = expected.iter().filter(|e| **e != "ok").collect();
            errors.is_empty() && warnings.iter().all(|w| found.iter().any(|d| render(d) == **w && d.severity == Severity::Warning))
        } else {
            errors == expected
        };
        if !ok {
            failures.push(format!("{file}: expected {expected:?}, got {:?}", found.iter().map(render).collect::<Vec<_>>()));
        }
    }
    (failures, unspecified)
}

#[test]
fn annotated_corpus() {
    let mut failures = Vec::new();
    let mut unspecified = Vec::new();
    for (dir, check) in [("syntax/pass", false), ("syntax/fail", false), ("check/pass", true), ("check/fail", true)] {
        let (f, u) = run(dir, check);
        failures.extend(f);
        unspecified.extend(u);
    }
    println!("{} cases listed as UNSPECIFIED", unspecified.len());
    for question in &unspecified { println!("UNSPECIFIED (listed, not failed) {question}"); }
    assert!(failures.is_empty(), "{} conformance failures:\n{}", failures.len(), failures.join("\n"));
}

/// After an error-free check, the elaborated IR is complete: it finalizes and round-trips.
#[test]
fn checked_programs_finalize_and_round_trip() {
    let mut checked = 0;
    for path in corpus("check/pass") {
        let source = fs::read_to_string(&path).unwrap();
        if source.contains("//! expect: UNSPECIFIED") { continue; }
        let (program, _) = parse_program(&source, path.to_str().unwrap());
        let (mut ir, lowered) = zorn_ir::lower(program.unwrap());
        assert!(lowered.is_empty(), "{}: {lowered:?}", path.display());
        let errors: Vec<_> = check_program(&mut ir, Platform::base(), &Options::default())
            .into_iter().filter(|d| d.severity == Severity::Error).collect();
        assert!(errors.is_empty(), "{}: {errors:?}", path.display());
        assert!(ir.expression_types.iter().all(Option::is_some), "{}: unfilled slot", path.display());
        zorn_ir::finalize(&ir, None).unwrap_or_else(|e| panic!("{}: finalize: {e}", path.display()));
        let bytes = zorn_ir::emit(&ir).unwrap_or_else(|e| panic!("{}: emit: {e}", path.display()));
        let back = zorn_ir::parse(&bytes).unwrap_or_else(|e| panic!("{}: parse: {e}", path.display()));
        assert_eq!(zorn_ir::emit(&back).unwrap(), bytes, "{}", path.display());
        checked += 1;
    }
    assert!(checked > 40, "only {checked} programs checked");
}

/// Runnable programs and patch bases are complete, valid programs: they check without errors.
#[test]
fn runnable_programs_and_patch_bases_check_cleanly() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/conformance");
    let mut files = corpus("run");
    for entry in fs::read_dir(root.join("patch")).unwrap() {
        let base = entry.unwrap().path().join("base.zorn");
        if base.exists() { files.push(base); }
    }
    let mut failures = Vec::new();
    for path in &files {
        let source = fs::read_to_string(path).unwrap();
        if source.contains("//! expect: UNSPECIFIED") { continue; }
        let errors: Vec<_> = diagnostics(&source, path.to_str().unwrap(), true).iter()
            .filter(|d| d.severity == Severity::Error).map(render).collect();
        if !errors.is_empty() { failures.push(format!("{}: {errors:?}", path.display())); }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The checker never panics on user input: mutants of every corpus program are diagnosed.
#[test]
fn mutated_corpus_never_panics() {
    const SWAPS: &[(&str, &str)] = &[
        ("move ", ""), ("in ", "inout "), ("inout ", "in "), ("inout ", ""), ("in ", ""), ("i64", "u8"), ("u8", "i64"),
        ("usize", "u32"), ("&&", "+"), ("+", "=="), ("true", "1"), ("0", "None"), ("Some(", "unwrap("), ("let ", "let mut "),
        ("return ", "return move "), ("arena_len", "arena_new"), ("swap(", "pair("), ("]", "]]"), ("State", "Pair"), ("f64", "str"),
    ];
    let mut runs = 0;
    let mut incomplete = Vec::new();
    for dir in ["check/pass", "check/fail", "run"] {
        for path in corpus(dir) {
            let source = fs::read_to_string(&path).unwrap();
            let lines: Vec<_> = source.lines().collect();
            let mut mutants: Vec<String> = (0..lines.len())
                .map(|skip| lines.iter().enumerate().filter(|(i, _)| *i != skip).map(|(_, l)| *l).collect::<Vec<_>>().join("\n"))
                .collect();
            for (from, to) in SWAPS {
                mutants.push(source.replace(from, to));
                mutants.push(source.replacen(from, to, 1));
            }
            for mutant in mutants {
                runs += 1;
                let (Some(program), parsed) = parse_program(&mutant, "mutant.zorn") else { continue };
                let (mut ir, lowered) = zorn_ir::lower(program);
                let checked = check_program(&mut ir, Platform::base(), &Options::default());
                let clean = parsed.is_empty() && lowered.is_empty() && checked.iter().all(|d| d.severity != Severity::Error);
                if clean && (ir.expression_types.iter().any(Option::is_none) || zorn_ir::finalize(&ir, None).is_err()) {
                    incomplete.push(mutant);
                }
            }
        }
    }
    assert!(runs > 1000);
    assert!(incomplete.is_empty(), "{} error-free mutants are not fully elaborated; first:\n{}", incomplete.len(), incomplete[0]);
}
