//! The `context_repeat` expression tag of `ir/v1` (DESIGN.md §10.3): one child, one concrete
//! parent array slot, no second stored count, the authored `_` retained in canonical text, and a
//! decoder that refuses inconsistent child/parent slots.

use zorn_ir::{ProgramIr, emit, finalize, lower, parse, render_source};
use zorn_syntax::parse_program;

const CONTEXTUAL: &str = "struct S { a: [i64; 3] } cell c { state: S; caps: []; }
fn c.init() -> S { return S { a: [0; _] }; }
fn c.step(inout s: S, dt: f64) -> void {}
fn f(x: i64) -> [i64; 3] { return [x; _]; }";

/// The IR of `source` with the given expression type slots (source preorder), as a checker fills them.
fn typed(source: &str, types: &[&str]) -> ProgramIr {
    let (ast, errors) = parse_program(source, "input.zorn");
    assert!(errors.is_empty(), "{errors:?}");
    let (mut ir, errors) = lower(ast.unwrap());
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(ir.expression_types.len(), types.len(), "{source}");
    ir.expression_types = types.iter().map(|t| Some((*t).into())).collect();
    ir
}

const TYPES: [&str; 5] = ["S", "[i64; 3]", "i64", "[i64; 3]", "i64"];

fn contextual() -> ProgramIr { typed(CONTEXTUAL, &TYPES) }
fn explicit() -> ProgramIr { typed(&CONTEXTUAL.replace("; _]", "; 3]"), &TYPES) }

fn wire(ir: &ProgramIr) -> String { String::from_utf8(emit(ir).unwrap()).unwrap() }

const NODE: &str = r#"{"expr":"context_repeat","type":"[i64; 3]","value":{"kind":{"expr":"name","type":"i64","value":"x"}}}"#;

#[test]
fn node_has_one_child_and_a_concrete_parent_slot() {
    let ir = contextual();
    let text = wire(&ir);
    // Preorder: the parent slot precedes its one child; there is no numeric count in the node.
    assert!(text.contains(NODE), "{text}");
    assert_eq!(text.matches(r#""expr":"context_repeat""#).count(), 2);
    assert!(!text.contains(r#""type":"[i64; _]""#));
    assert_eq!(parse(text.as_bytes()).unwrap(), ir);
    // `source` keeps the authored spelling instead of turning `_` into a literal.
    let (source, _) = render_source(&ir);
    assert!(source.contains("return [x; _];") && source.contains("S { a: [0; _] }"), "{source}");
    assert_eq!(source.matches("; 3]").count(), 2, "only the two declared types spell the extent: {source}");
}

#[test]
fn explicit_repeat_keeps_its_node_and_identities_differ_only_where_spelled() {
    let (ctx, exp) = (contextual(), explicit());
    assert!(wire(&exp).contains(
        r#"{"expr":"repeat","type":"[i64; 3]","value":[{"kind":{"expr":"name","type":"i64","value":"x"}},{"radix":"decimal","suffix":null,"value":3}]}"#));
    let (c, e) = (finalize(&ctx, None).unwrap(), finalize(&exp, None).unwrap());
    // Same layout and schema …
    assert_eq!(ctx.types, exp.types);
    assert_eq!(c.manifest.state_type_hash, e.manifest.state_type_hash);
    assert_eq!(ctx.types["[i64; 3]"].type_hash, exp.types["[i64; 3]"].type_hash);
    // … but distinct program and body identities for the distinct spelling.
    assert_ne!(c.ir_hash, e.ir_hash);
    for body in ["c.init", "f"] {
        assert_ne!(c.fn_body_hashes[body], e.fn_body_hashes[body], "{body}");
    }
    assert_eq!(c.fn_body_hashes["c.step"], e.fn_body_hashes["c.step"]);
}

#[test]
fn nested_repeats_record_each_resolved_extent() {
    let source = "fn g() -> [[u8; 2]; 3] { return [[7; _]; _]; }";
    let ir = typed(source, &["[[u8; 2]; 3]", "[u8; 2]", "u8"]);
    let text = wire(&ir);
    assert!(text.contains(r#"{"expr":"context_repeat","type":"[[u8; 2]; 3]","value":{"kind":{"expr":"context_repeat","type":"[u8; 2]","value""#), "{text}");
    assert_eq!(parse(text.as_bytes()).unwrap(), ir);
}

#[test]
fn decoder_refuses_inconsistent_or_redundant_fields() {
    let text = wire(&contextual());
    let child = r#"{"kind":{"expr":"name","type":"i64","value":"x"}}"#;
    let count = r#"{"radix":"decimal","suffix":null,"value":3}"#;
    for (why, bad) in [
        ("unresolved extent", NODE.replace("[i64; 3]", "[i64; _]")),
        ("zero extent", NODE.replace("[i64; 3]", "[i64; 0]")),
        ("non-canonical extent", NODE.replace("[i64; 3]", "[i64; 03]")),
        ("element slot differs from the parent", NODE.replace("[i64; 3]", "[u8; 3]")),
        ("child slot differs from the parent", NODE.replace(r#""type":"i64""#, r#""type":"u8""#)),
        ("non-array parent", NODE.replace("[i64; 3]", "i64")),
        ("redundant count", NODE.replace(r#""type":"[i64; 3]","#, &format!(r#""count":{count},"type":"[i64; 3]","#))),
        ("two children", NODE.replace(&format!(r#""value":{child}"#), &format!(r#""value":[{child},{count}]"#))),
        ("missing child", NODE.replace(&format!(r#","value":{child}"#), "")),
    ] {
        let tampered = text.replace(NODE, &bad);
        assert_ne!(tampered, text, "{why}");
        assert!(parse(tampered.as_bytes()).is_err(), "accepted {why}: {bad}");
    }
    // An explicit repeat relabeled as contextual still carries a count and is refused.
    let explicit = wire(&explicit()).replace(r#""expr":"repeat""#, r#""expr":"context_repeat""#);
    assert!(parse(explicit.as_bytes()).is_err());
}
