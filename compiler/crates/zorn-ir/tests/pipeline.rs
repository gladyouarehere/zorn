use zorn_ir::{FrameSlot, PrefixError, ProgramIr, emit, finalize, ir_to_ast, lower, lower_migrate, parse, render_source, resolve_prefix};
use zorn_syntax::{FileKind, parse_program};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

fn ir(src: &str) -> ProgramIr {
    let (ast, errors) = parse_program(src, "input.zorn");
    assert!(errors.is_empty(), "{errors:?}");
    let (ir, errors) = lower(ast.unwrap());
    assert!(errors.is_empty(), "{errors:?}");
    ir
}

#[test]
fn accepted_corpus_survives_the_source_projection() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/conformance/check/pass");
    let mut cases = 0;
    for path in fs::read_dir(dir).unwrap() {
        let path = path.unwrap().path();
        if path.extension().is_none_or(|s| s != "zorn") { continue; }
        let source = fs::read_to_string(&path).unwrap();
        let initial = ir(&source);
        let (rendered, spans) = render_source(&initial);
        assert_eq!(rendered, zorn_syntax::fmt_program(&ir_to_ast(&initial)));
        assert!(!spans.entries.is_empty());
        assert_eq!(ir(&rendered), initial, "{}", path.display());
        cases += 1;
    }
    assert!(cases != 0, "empty conformance corpus");
}

#[test]
fn ir_cannot_import_comment_text_that_breaks_source_projection() {
    for marker in ["//", "///"] {
        let ir = ir(&format!("{marker}unique comment\nstruct S {{ n: u8 }}"));
        let encoded = String::from_utf8(emit(&ir).unwrap()).unwrap();
        assert_eq!(parse(encoded.as_bytes()).unwrap(), ir);
        for bad in [r"split\u0000comment", r"split\ncomment"] {
            assert!(parse(encoded.replace("unique comment", bad).as_bytes()).is_err());
        }
    }
}

#[test]
fn hash_prefixes_are_unambiguous_or_report_candidates() {
    let a = format!("aabbccdd{}", "1".repeat(56));
    let b = format!("aabbccdd{}", "2".repeat(56));
    assert_eq!(resolve_prefix("#aabbccdd", [&*a, &*a]), Ok(&*a));
    assert_eq!(resolve_prefix("aabbccdd2", [&*a, &*b]), Ok(&*b));
    assert_eq!(resolve_prefix("aabbccdd", [&*b, &*a]), Err(PrefixError::Ambiguous(vec![&*a, &*b])));
    assert_eq!(resolve_prefix("11111111", [&*a]), Err(PrefixError::NoMatch));
    assert_eq!(resolve_prefix("AAbbccdd", [&*a]), Err(PrefixError::Invalid));
}

#[test]
fn whole_program_ir_matches_golden_bytes_and_digest() {
    let mut program = ir("struct S { n: u8 } cell c { state: S; caps: []; }
        fn c.init() -> S { return S { n: 0x2Au8 }; }
        fn c.step(inout s: S, dt: f64) -> void {}");
    program.expression_types = vec![Some("S".into()), Some("u8".into())];
    let golden = include_bytes!("golden/cell.ir.json").as_slice();
    let artifact = finalize(&program, None).unwrap();
    assert_eq!(emit(&program).unwrap(), golden);
    assert_eq!(artifact.ir_json, golden);
    assert_eq!(artifact.ir_hash, format!("{:x}", Sha256::digest(golden)));
}

#[test]
fn signature_hash_uses_types_modes_and_sorted_caps_not_parameter_names() {
    let base = "extern \"C\" fn log(in msg: str) caps [b, a] -> void; fn f(x: u8) -> u8 { return x; }";
    let a = ir(base);
    let b = ir(&base.replace("msg:", "text:").replace("b, a", "a, b"));
    assert_eq!(a.signatures, b.signatures);
    assert_ne!(a.signatures["f"], ir(&base.replace("x: u8", "in x: u8")).signatures["f"]);
    assert_ne!(a.signatures["log"], ir(&base.replace("b, a", "a")).signatures["log"]);
}

#[test]
fn signature_hash_matches_domain_tagged_preimage() {
    let vector = ir("fn f(in input: i64) caps [log, clock] -> i64 { return input; }");
    let i64_hash = Sha256::digest(br#"{"kind":"primitive","name":"i64","zorn":"type/v1"}"#);
    let preimage = format!(r#"{{"caps":["clock","log"],"name":"f","params":[{{"mode":"in","type_hash":"{i64_hash:x}"}}],"return":"{i64_hash:x}","zorn":"fn-sig/v1"}}"#);
    assert_eq!(vector.signatures["f"], format!("{:x}", Sha256::digest(preimage.as_bytes())));
}

#[test]
fn inferred_locals_and_parameters_contribute_to_frame_bound() {
    let mut ir = ir("fn f(in a: [u8; 100], x: i64) -> void { let local = x; let extra: u8 = 0; }");
    assert_eq!(ir.frames["f"], [FrameSlot::Borrow, FrameSlot::Type("i64".into()), FrameSlot::Inferred(0), FrameSlot::Type("u8".into())]);
    assert_eq!(ir.frame_size("f"), None);
    ir.expression_types[0] = Some("i64".into());
    assert_eq!(ir.frame_size("f"), Some(32));
}

#[test]
fn diagnostic_spans_use_tokens_not_formatted_widths() {
    let src = "struct\n   Empty {}\nstruct D { a: [u8;\n 0x0_0  ] }\nstruct   D { b: i8 }";
    let ast = parse_program(src, "where.zorn").0.unwrap();
    let (_, errors) = lower(ast);
    let actual: Vec<_> = errors.iter().map(|d| (d.code, &src[d.span.start..d.span.end])).collect();
    assert_eq!(actual, [("E_EMPTY_STRUCT", "Empty"), ("E_ARRAY_LEN_ZERO", "0x0_0"), ("E_DUPLICATE_DEF", "D")]);
}

#[test]
fn migrations_bind_old_qualified_mentions_to_the_base() {
    let base = ir("enum Mode { On } struct State { mode: Mode }");
    let new = ir("enum Mode { On, Off } struct State { mode: Mode, n: i64 }");
    let old_state = &base.types["State"].type_hash;
    let old_mode = &base.types["Mode"].type_hash;
    let source = format!("patch c base #12345678 {{ migrate State#{} -> State (old) {{ let m: Mode#{} = Mode#{}::On; return State {{ n: 1, ..old }}; }} }}", &old_state[..8], &old_mode[..8], &old_mode[..8]);
    let build = |text: &str| {
        let standalone = ir(text);
        let FileKind::Patch(patch) = &standalone.ast.kind else { panic!() };
        lower_migrate(&patch.kind.items[0], &new, &base)
    };
    let (migration, errors) = build(&source);
    assert!(errors.is_empty(), "{errors:?}");
    let migration = migration.unwrap();
    assert_eq!(migration.old_types["Mode"], *old_mode);
    assert_eq!(migration.from_type_hash, *old_state);
    assert_eq!(migration.to_type_hash, new.types["State"].type_hash);
    for (text, code) in [(source.replace(&old_mode[..8], "deadbeef"), "E_PATCH_HASH_MISMATCH"),
                         (source.replace("Mode#", "Missing#"), "E_MIGRATE_UNKNOWN_TYPE")] {
        let (m, diagnostics) = build(&text);
        assert!(m.is_none());
        assert!(diagnostics.iter().any(|d| d.code == code));
    }
}

#[test]
fn deep_structured_expression_roundtrips_with_its_checked_types() {
    let src = format!("fn f() -> i64 {{ return {}1; }}", "~".repeat(100));
    let mut ir = ir(&src);
    ir.expression_types.fill(Some("i64".into()));
    let encoded = emit(&ir).unwrap();
    assert_eq!(parse(&encoded).unwrap(), ir);
}

#[test]
fn unchecked_expressions_cannot_be_finalized() {
    let ir = ir("struct S { n: i64 } cell c { state: S; } fn c.init() -> S { return S { n: 0 }; }");
    assert!(finalize(&ir, None).is_err());
}
