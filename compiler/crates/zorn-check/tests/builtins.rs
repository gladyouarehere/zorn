//! The public built-in table (`zorn_check::builtins`) matches what the checker accepts: every
//! name is reserved, every effectful built-in is listed, and every documented form type-checks
//! with its documented modes, parameter types and result type.
use std::collections::BTreeSet;

use zorn_check::{Options, Platform, builtins::{BUILTINS, Form}, check_program};
use zorn_syntax::{Diagnostic, Mode, diag::Severity, parse_program};

fn check(src: &str) -> Vec<Diagnostic> {
    let (program, parsed) = parse_program(src, "builtins.zorn");
    assert!(parsed.is_empty(), "parse: {parsed:?}\n{src}");
    let (mut ir, lowered) = zorn_ir::lower(program.unwrap());
    assert!(lowered.is_empty(), "lower: {lowered:?}\n{src}");
    check_program(&mut ir, Platform::base(), &Options::default())
}

fn error_codes(src: &str) -> Vec<String> {
    check(src).into_iter().filter(|d| d.severity == Severity::Error).map(|d| d.code.to_string()).collect()
}

/// A documented type with `T` and `I` instantiated as `i64`.
fn concrete(ty: &str) -> String {
    if ty == "T" || ty == "I" { "i64".to_string() } else { ty.replace("<T>", "<i64>") }
}

/// A run-once program that declares one local per parameter, calls form `form` of `name` with
/// its documented modes and binds the result with its documented type. `drop` names one
/// argument whose `in`/`inout` marker is left out.
fn program(name: &str, form: &Form, drop: Option<usize>) -> String {
    let mut src = String::new();
    let mut args = Vec::new();
    for (i, ((_, ty), mode)) in form.params.iter().zip(form.modes).enumerate() {
        let ty = concrete(ty);
        let local = format!("p{i}");
        let init = match ty.as_str() {
            "str" => {
                args.push("\"x\"".to_string());
                continue;
            }
            "Handle<i64>" => {
                src.push_str(&format!("let mut pool{i}: Arena<i64> = arena_new();\n"));
                format!("arena_alloc(inout pool{i}, 1)")
            }
            "Arena<i64>" => "arena_new()".to_string(),
            "Seq<i64>" => "seq_new()".to_string(),
            "Bytes" => "bytes_new()".to_string(),
            "String" => "string_new()".to_string(),
            t if t.starts_with("Option<") => "Some(1)".to_string(),
            "bool" => "true".to_string(),
            _ => "1".to_string(),
        };
        src.push_str(&format!("let mut {local}: {ty} = {init};\n"));
        let marker = match mode {
            _ if drop == Some(i) => "",
            Mode::In => "in ",
            Mode::InOut => "inout ",
            _ => "",
        };
        args.push(format!("{marker}{local}"));
    }
    let call = format!("{name}({})", args.join(", "));
    match form.result {
        "void" => src.push_str(&format!("{call};\n")),
        result => src.push_str(&format!("let r: {} = {call};\n", concrete(result))),
    }
    if name != "exit" {
        src.push_str("exit(0);\n");
    }
    src
}

#[test]
fn every_builtin_name_is_unique_and_reserved() {
    let mut seen = BTreeSet::new();
    for b in BUILTINS {
        assert!(seen.insert(b.name), "duplicate built-in {}", b.name);
        assert!(!b.forms.is_empty(), "{} has no form", b.name);
        let codes = error_codes(&format!("fn {}() -> void {{}}\nreturn;\n", b.name));
        assert!(codes.iter().any(|c| c == "E_RESERVED_NAME"), "{}: {codes:?}", b.name);
    }
}

#[test]
fn every_effect_builtin_is_in_the_table() {
    for effect in zorn_ir::EFFECT_BUILTINS {
        assert!(zorn_check::builtins::lookup(effect.name).is_some(), "{} missing", effect.name);
    }
}

#[test]
fn every_form_checks_as_documented() {
    for b in BUILTINS {
        for form in b.forms {
            assert_eq!(form.modes.len(), form.params.len(), "{}: one documented parameter per mode", b.name);
            let src = program(b.name, form, None);
            let codes = error_codes(&src);
            assert!(codes.is_empty(), "{codes:?}\n{src}");
        }
    }
}

#[test]
fn a_dropped_borrow_marker_is_a_mode_mismatch() {
    // Alternative forms are selected by their marker, so only each default form is probed.
    let mut probed = 0;
    for b in BUILTINS {
        let form = &b.forms[0];
        if let Some(i) = form.modes.iter().position(|m| matches!(m, Mode::In | Mode::InOut)) {
            let src = program(b.name, form, Some(i));
            let codes = error_codes(&src);
            assert!(codes.iter().any(|c| c == "E_ARG_MODE_MISMATCH"), "{codes:?}\n{src}");
            probed += 1;
        }
    }
    assert!(probed > 20, "only {probed} built-ins take a borrow");
}
