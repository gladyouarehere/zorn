use std::{fs, path::Path};

use zorn_syntax::{fmt_program, parse_program};

#[test]
fn annotated_syntax_corpus() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/conformance/syntax");
    if !root.exists() {
        return;
    }
    let mut failures = Vec::new();
    for kind in ["pass", "fail"] {
        let mut files: Vec<_> = fs::read_dir(root.join(kind)).unwrap()
            .map(|entry| entry.unwrap().path()).filter(|path| path.extension().is_some_and(|ext| ext == "zorn")).collect();
        files.sort();
        assert!(!files.is_empty(), "empty syntax/{kind} corpus");
        for path in files {
            let file = path.to_str().unwrap();
            let source = fs::read_to_string(&path).unwrap();
            let expected: Vec<_> = source.lines().filter_map(|line| line.strip_prefix("//! expect: ")).collect();
            assert!(!expected.is_empty(), "{file}: missing annotation");
            if expected.iter().any(|annotation| annotation.starts_with("UNSPECIFIED ")) {
                assert_eq!(expected.len(), 1, "{file}: mixed expectations");
                continue;
            }
            let (program, diagnostics) = parse_program(&source, file);
            let actual: Vec<_> = diagnostics.iter().map(|diag| {
                format!("{} @ {}:{}", diag.code, diag.span.line, diag.span.col)
            }).collect();
            if expected == ["ok"] {
                if let Some(program) = program {
                    let formatted = fmt_program(&program);
                    let (again, problems) = parse_program(&formatted, file);
                    if again.as_ref() != Some(&program) || !problems.is_empty() {
                        failures.push(format!("{file}: format/reparse changed AST or trivia\n{formatted}\n{problems:?}"));
                    }
                } else {
                    failures.push(format!("{file}: expected ok, got {actual:?}"));
                }
            } else if program.is_some() || actual != expected {
                failures.push(format!("{file}: expected {expected:?}, got {actual:?}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
