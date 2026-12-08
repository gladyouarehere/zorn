use super::*;

fn checked(source: &str, file: &str, types: &[&str]) -> ProgramIr {
    let (ast, diagnostics) = zorn_syntax::parse_program(source, file);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let (mut ir, diagnostics) = crate::lower(ast.unwrap());
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(ir.expression_types, vec![None; types.len()]);
    ir.expression_types = types.iter().map(|name| Some((*name).into())).collect();
    ir
}

#[test]
fn slots_follow_the_structured_tree_in_source_preorder() {
    let ir = checked(
        "struct State { b: bool }
         cell c { state: State; invariant: state.b; }
         fn c.f(inout dst: [i64; 2], take: bool, input: Option<i64>) -> i64 {
             dst[0usize] = 4i64;
             if take { for i in 1u32..2u32 { assert true; } } else { assert false; }
             match input { Some(x) => { return x; }, None => { return 7i64; } }
         }",
        "test.zorn",
        &[
            "bool", "State", "i64", "[i64; 2]", "usize", "i64", "bool", "u32", "u32",
            "bool", "bool", "Option<i64>", "i64", "i64",
        ],
    );
    let wire = encode(&ir).unwrap();
    let decoded = decode(&wire).unwrap();
    assert_eq!(decoded, (ir.ast.clone(), ir.expression_types.clone()));
    let mut recorded = Vec::new();
    walk_wire(&mut wire.clone(), &mut |object, _| {
        if let Some(tag) = object.get("expr") {
            recorded.push((tag.as_str().unwrap().to_owned(), object["type"].as_str().unwrap().to_owned()));
        }
        Ok(())
    }).unwrap();
    assert_eq!(
        recorded.iter().map(|(tag, ty)| (tag.as_str(), ty.as_str())).collect::<Vec<_>>(),
        [
            ("field", "bool"), ("name", "State"),
            ("index", "i64"), ("name", "[i64; 2]"), ("integer", "usize"), ("integer", "i64"),
            ("name", "bool"), ("integer", "u32"), ("integer", "u32"), ("bool", "bool"), ("bool", "bool"),
            ("name", "Option<i64>"), ("name", "i64"), ("integer", "i64"),
        ],
    );
    assert!(crate::parse(&crate::emit(&ir).unwrap()).is_ok());
    let mut incomplete = ir;
    incomplete.expression_types[4] = None;
    assert!(encode(&incomplete).is_err());
    incomplete.expression_types[4] = Some("Imaginary".into());
    assert!(encode(&incomplete).is_err());
    incomplete.expression_types[4] = Some("usize".into());
    incomplete.expression_types.push(Some("i64".into()));
    assert!(encode(&incomplete).is_err());
}

#[test]
fn ir_decoder_rejects_duplicate_json_keys() {
    let ir = checked("fn f() -> i64 { return 1; }", "", &["i64"]);
    let encoded = crate::emit(&ir).unwrap();
    assert_eq!(crate::parse(&encoded).unwrap(), ir);
    let duplicate = std::str::from_utf8(&encoded).unwrap()
        .replacen(r#""type":"i64""#, r#""type":"i64","type":"i64""#, 1);
    assert_eq!(crate::parse(duplicate.as_bytes()).unwrap_err(), "duplicate JSON key");
}

#[test]
fn nested_sequence_types_round_trip_with_element_dependent_hashes() {
    let ir = checked("struct Item { value: Bytes } struct Bag { items: Seq<Seq<Item>> }", "", &[]);
    let encoded = crate::emit(&ir).unwrap();
    assert_eq!(crate::parse(&encoded).unwrap(), ir);
    assert_eq!(std::str::from_utf8(&encoded).unwrap().matches(r#""type_kind":"seq""#).count(), 2);
    let inner = &ir.types["Seq<Item>"];
    let outer = &ir.types["Seq<Seq<Item>>"];
    assert_eq!((outer.kind.as_str(), outer.size, outer.align, outer.copy, outer.elem.as_deref()),
        ("seq", 16, 8, false, Some("Seq<Item>")));
    assert_eq!(outer.type_hash, hash(&json!({"zorn":"type/v1", "kind":"seq", "elem":inner.type_hash})));
    let changed = checked("struct Item { value: u8 } struct Bag { items: Seq<Seq<Item>> }", "", &[]);
    assert_ne!(outer.type_hash, changed.types["Seq<Seq<Item>>"].type_hash);
}

#[test]
fn reordering_declarations_or_cell_members_only_changes_program_hash() {
    let state = "struct S { ready: bool }";
    let cell = "cell c { state: S; invariant: state.ready; }";
    let reordered_cell = "cell c { invariant: state.ready; state: S; }";
    let function = "fn c.ready(in s: S) -> bool { return s.ready; }";
    let finalize = |items: [&str; 3]| {
        let ir = checked(&items.join("\n"), "test.zorn", &["bool", "S", "bool", "S"]);
        crate::finalize(&ir, None).unwrap()
    };
    let original = finalize([state, cell, function]);
    let mut expected_manifest = original.manifest;
    for (edit, items) in [
        ("top-level order", [state, function, cell]),
        ("cell member order", [state, reordered_cell, function]),
    ] {
        let reordered = finalize(items);
        assert_ne!(reordered.ir_json, original.ir_json, "{edit}");
        assert_ne!(reordered.ir_hash, original.ir_hash, "{edit}");
        expected_manifest.ir_hash = reordered.ir_hash;
        assert_eq!(reordered.manifest, expected_manifest, "{edit}");
    }
}

#[test]
fn body_hashes_have_only_semantic_dependencies() {
    let source = "/// State docs
                  struct State { x: i64, y: i64 }
                  cell c { state: State; invariant: state.x > 0; invariant: true; }
                  fn helper() -> i64 { return 1; }
                  fn c.read(in s: State) caps [log, clock] -> i64 {
                      // Running total
                      let total: i64 = 0x2Ai64; return s.x + total + helper();
                  }";
    let types = &[
        "bool", "i64", "State", "i64", "bool", "i64", "i64", "i64", "i64", "i64", "State", "i64", "i64",
    ];
    let original = checked(source, "first.zorn", types);
    let original_json = crate::emit(&original).unwrap();
    let hashes = body_hashes(&original).unwrap();
    assert_eq!(hashes.keys().map(String::as_str).collect::<Vec<_>>(), ["@0", "@1", "c.read", "helper"]);

    let moved = checked(&source.replace("return 1", "\n\nreturn 1"), "elsewhere.zorn", types);
    assert_eq!(original_json, crate::emit(&moved).unwrap());

    for (from, to) in [
        ("State docs", "Other docs"),
        ("Running total", "Intermediate value"),
        ("0x2Ai64", "42"),
        ("log, clock", "clock, log"),
    ] {
        let changed = checked(&source.replace(from, to), "first.zorn", types);
        assert_eq!(original.signatures, changed.signatures);
        assert_eq!(hashes, body_hashes(&changed).unwrap());
        assert_ne!(original_json, crate::emit(&changed).unwrap());
    }

    for (from, to, changed_names) in [
        ("total", "result", &["c.read"][..]),
        ("return 1", "return 2", &["helper"][..]),
        ("x: i64, y: i64", "y: i64, x: i64", &["@0", "c.read"][..]),
    ] {
        let changed = checked(&source.replace(from, to), "first.zorn", types);
        assert_ne!(original_json, crate::emit(&changed).unwrap(), "{from} → {to}");
        let changed = body_hashes(&changed).unwrap();
        assert_eq!(changed["@1"], hashes["@1"]);
        for name in ["@0", "c.read", "helper"] {
            assert_eq!(changed[name] != hashes[name], changed_names.contains(&name), "{name}");
        }
    }
}

#[test]
fn body_hash_golden_vector() {
    let ir = checked("fn answer() -> i64 { return 0x2Ai64; }", "", &["i64"]);
    let mut wire = encode(&ir).unwrap();
    let body = wire["tree"]["kind"]["program"][0]["kind"]["function"]["body"].take();
    let preimage = body_preimage(body, &ir.types).unwrap();
    assert_eq!(
        crate::canonical(&preimage),
        br#"{"body":[{"return":{"expr":"integer","type":"13af7c333037d413aa448b647c99cbb29c96f763e6a9913f1bdf484892ecdf0e","value":42}}],"zorn":"fn_body/v1"}"#,
    );
    assert_eq!(
        body_hashes(&ir).unwrap()["answer"],
        "e8a058ef28a2d03568c3a50f55298327d50093929d943dca0cfb68155d8e8590",
    );
}

#[test]
fn numeric_wire_values_keep_source_presentation_separate() {
    let ir = checked(
        "fn narrow() -> f32 { return 1.234567890123; }
         fn midpoint() -> f32 { return 1.0000000596046448; }
         fn wide() -> f64 { return 1.0e-200; }
         fn single() -> f32 { return 1.25f32; }
         fn double() -> f64 { return -0.0f64; }
         fn repeat() -> [u8; 2] { return [0b1010u8; 0x2]; }
         fn lowest() -> i8 { return -0x80i8; }
         fn highest() -> u64 { return 18_446_744_073_709_551_615u64; }",
        "literals.zorn",
        &["f32", "f32", "f64", "f32", "f64", "f64", "[u8; 2]", "u8", "i8", "i8", "u64"],
    );
    let encoded = crate::emit(&ir).unwrap();
    let decoded = crate::parse(&encoded).unwrap();
    assert_eq!(ir, decoded);
    assert_eq!(zorn_syntax::fmt_program(&ir.ast), zorn_syntax::fmt_program(&decoded.ast));
    let json = std::str::from_utf8(&encoded).unwrap();
    assert!(json.contains(r#""bits":"3fa00000""#));
    assert!(json.contains(r#""bits":"3f800001""#));
    assert!(json.contains(r#""bits":"0000000000000000""#));
    assert!(json.contains(r#""value":18446744073709551615"#));
    assert!(json.contains(r#""presentation":["1","234567890123",null]"#));
    assert!(!json.contains("literals.zorn"));

    let rounded = checked("fn narrow() -> f32 { return 1.2345679f32; }", "", &["f32"]);
    assert_eq!(body_hashes(&ir).unwrap()["narrow"], body_hashes(&rounded).unwrap()["narrow"]);
}

#[test]
fn malformed_typed_nodes_are_rejected() {
    let ir = checked("fn f() -> f32 { return -1.234567890123; }", "", &["f32", "f32"]);
    let wire = encode(&ir).unwrap();
    let unary = "/tree/kind/program/0/kind/function/body/kind/0/kind/return/kind";
    let literal = format!("{unary}/value/1/kind");
    for (path, replacement) in [
        (format!("{unary}/value"), json!(["neg"])),
        (format!("{literal}/type"), json!(null)),
        (format!("{literal}/type"), json!("f64")),
        (format!("{literal}/value/bits"), json!("3F9E0652")),
        (format!("{literal}/value/bits"), json!("7fc00000")),
        (format!("{literal}/value/presentation"), json!(["2", "0", null])),
    ] {
        let mut malformed = wire.clone();
        *malformed.pointer_mut(&path).unwrap() = replacement;
        assert!(decode(&malformed).is_err(), "accepted mutation at {path}");
    }
    let mut malformed = wire.clone();
    malformed.pointer_mut(&literal).unwrap().as_object_mut().unwrap().remove("type");
    assert!(decode(&malformed).is_err());
    let mut malformed = wire;
    malformed["tree"]["span"] = json!({"file": "spoofed.zorn"});
    assert!(decode(&malformed).is_err());
}

#[test]
fn decoder_limits_expression_nesting_before_rebuilding_the_ast() {
    let ir = checked("fn f() -> bool { return false; }", "", &["bool"]);
    let mut wire = encode(&ir).unwrap();
    let body = &mut wire["tree"]["kind"]["program"][0]["kind"]["function"]["body"]["kind"][0]["kind"]["return"];
    for _ in 0..128 {
        *body = Value::Object(Map::from_iter([(
            "kind".into(),
            Value::Object(Map::from_iter([
                ("expr".into(), json!("unary")),
                ("type".into(), json!("bool")),
                ("value".into(), Value::Array(vec![json!("not"), body.take()])),
            ])),
        )]));
    }
    assert_eq!(decode(&wire).unwrap_err(), "IR syntax nested too deeply");
}

#[test]
fn migration_nodes_round_trip_with_full_old_type_references() {
    let old = checked("struct Node { value: i64 } enum Mode { Ready }", "", &[]);
    let node_hash = &old.types["Node"].type_hash;
    let mode_hash = &old.types["Mode"].type_hash;
    let node = format!("Node#{node_hash}");
    let mode = format!("Mode#{mode_hash}");
    let source = format!(
        "patch c base #{} {{
             struct Node {{ value: i64 }}
             migrate {node} -> Node (old) {{
                 assert {mode}::Ready == {mode}::Ready;
                 return Node {{ value: migrate(in old.value), ..old }};
             }}
         }}",
        "f".repeat(64),
    );
    let mut ir = checked(&source, "", &["bool", &mode, &mode, "Node", "i64", "i64", &node]);
    for (old_name, resolved) in [("Node", node), ("Mode", mode)] {
        let mut layout = old.types[old_name].clone();
        layout.name = resolved.clone();
        ir.types.insert(resolved, layout);
    }

    let mut wire = encode(&ir).unwrap();
    assert_eq!(decode(&wire).unwrap(), (ir.ast, ir.expression_types));
    wire["tree"]["kind"]["patch"]["kind"]["base"] = json!("ffffffff");
    assert!(decode(&wire).is_err());
}
