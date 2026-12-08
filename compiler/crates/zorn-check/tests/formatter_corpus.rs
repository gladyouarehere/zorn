//! Formatting is a source projection: it must retain syntax, comments and checked IR identity.
use std::{fs, path::{Path, PathBuf}};

use zorn_check::{Options, Platform, check_program};
use zorn_syntax::{FileKind, Program, TokenKind, diag::Severity, fmt_program, lex, parse_program};

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "zorn") {
            out.push(path);
        }
    }
}

fn comments(source: &str) -> Vec<String> {
    let (tokens, errors) = lex(source, "comments.zorn");
    assert!(errors.is_empty(), "{errors:?}");
    let mut comments: Vec<_> = tokens.into_iter().filter_map(|token| match token.kind {
        TokenKind::Comment(comment) => Some(serde_json::to_string(&comment).unwrap()),
        _ => None,
    }).collect();
    // Comments in expression and type positions are attached to their enclosing node.
    comments.sort();
    comments
}

fn checked_program(program: Program) -> Option<zorn_ir::FinalIr> {
    if !matches!(program.kind, FileKind::Program(_)) { return None; }
    let (mut ir, diagnostics) = zorn_ir::lower(program);
    if diagnostics.iter().any(|d| d.severity == Severity::Error) { return None; }
    if check_program(&mut ir, Platform::base(), &Options::default())
        .iter().any(|d| d.severity == Severity::Error) { return None; }
    Some(zorn_ir::finalize(&ir, None).expect("an error-free program must finalize"))
}

#[test]
fn corpus_and_examples_keep_syntax_comments_and_checked_ir() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut files = Vec::new();
    for dir in ["tests/conformance", "examples"] { sources(&root.join(dir), &mut files); }
    files.sort();
    assert!(files.len() > 500, "expected the complete corpus and examples");

    let mut failures = Vec::new();
    let mut parsed = 0;
    let mut hashed = 0;
    for path in &files {
        let source = fs::read_to_string(path).unwrap();
        let label = path.to_str().unwrap();
        let (Some(original), _) = parse_program(&source, label) else { continue };
        parsed += 1;
        let formatted = fmt_program(&original);
        let (reparsed, diagnostics) = parse_program(&formatted, label);
        let Some(reparsed) = reparsed else {
            failures.push(format!("{}: formatted text does not parse: {diagnostics:?}", path.display()));
            continue;
        };
        if original != reparsed { failures.push(format!("{}: syntax or trivia changed", path.display())); }
        if comments(&source) != comments(&formatted) { failures.push(format!("{}: comments changed", path.display())); }
        if formatted != fmt_program(&reparsed) { failures.push(format!("{}: not idempotent", path.display())); }
        if let Some(before) = checked_program(original) {
            hashed += 1;
            if before.source != formatted { failures.push(format!("{}: checked source differs from fmt", path.display())); }
            let after = checked_program(reparsed);
            if after.as_ref().map(|ir| &ir.ir_hash) != Some(&before.ir_hash) {
                failures.push(format!("{}: checked IR hash changed", path.display()));
            }
        }
    }
    println!("{} files, {parsed} parsed, {hashed} complete checked programs", files.len());
    assert!(parsed > 400, "too few parseable inputs");
    assert!(hashed > 40, "too few complete checked programs");
    assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), failures.join("\n"));
}
