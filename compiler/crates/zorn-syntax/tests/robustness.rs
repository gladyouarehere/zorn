use zorn_syntax::{SpanKind, fmt_program_spanned, lex, parse_expr, parse_program, parse_stmts};

#[test]
fn depth_boundaries_and_hostile_nesting() {
    for (open, close) in [("(", ")"), ("~", ""), ("f(", ")"), ("[", "]")] {
        let nest = |count| format!("{}1{}", open.repeat(count), close.repeat(count));
        let (_, diagnostics) = parse_expr(nest(127), "expr.zorn");
        assert!(diagnostics.is_empty(), "{open}: {diagnostics:?}");
        let (expr, diagnostics) = parse_expr(nest(128), "expr.zorn");
        assert!(expr.is_none(), "{open}: accepted a 129-level expression");
        assert_eq!(diagnostics[0].code, "E_PARSE_TOO_DEEP");
    }
    let nested_types = |count| format!("struct S {{ item: {}i64{} }}", "Option<".repeat(count), ">".repeat(count));
    assert!(parse_program(nested_types(127), "type.zorn").0.is_some());
    assert_eq!(parse_program(nested_types(128), "type.zorn").1[0].code, "E_PARSE_TOO_DEEP");
    let nested_blocks = |count| format!("fn f() -> void {{ {}{} }}", "if true {".repeat(count), "}".repeat(count));
    assert!(parse_program(nested_blocks(127), "block.zorn").0.is_some());
    assert_eq!(parse_program(nested_blocks(128), "block.zorn").1[0].code, "E_PARSE_TOO_DEEP");
    let exec_blocks = |count| format!("{}{}", "if true {".repeat(count), "}".repeat(count));
    assert!(parse_stmts(exec_blocks(128), "exec.zorn").0.is_some());
    assert_eq!(parse_stmts(exec_blocks(129), "exec.zorn").1[0].code, "E_PARSE_TOO_DEEP");

    for (open, close) in [
        ("f(", ")"), ("Node {x:", "}"), ("a[", "]"), ("Some(", ")"), ("cast<i64>(", ")"),
    ] {
        let combined = format!("fn f() -> void {{ {}return {}cast<{}i64{}>(1){}; {} }}",
            "if true {".repeat(127), open.repeat(126), "Option<".repeat(127),
            ">".repeat(127), close.repeat(126), "}".repeat(127));
        let (program, diagnostics) = parse_program(&combined, "combined.zorn");
        let program = program.unwrap_or_else(|| panic!("{diagnostics:?}"));
        let canonical = fmt_program_spanned(&program).0;
        let reparsed = parse_program(canonical, "combined.zorn").0.unwrap();
        assert_eq!(program, reparsed);
    }

    let source = format!("fn f() -> i64 {{ return {}1{}; }}", "(".repeat(10_000), ")".repeat(10_000));
    let (program, diagnostics) = parse_program(&source, "hostile.zorn");
    assert!(program.is_none());
    assert_eq!(diagnostics.iter().map(|diag| diag.code).collect::<Vec<_>>(), ["E_PARSE_TOO_DEEP"]);
    assert_eq!(diagnostics[0].span.start, source.find("return ").unwrap() + "return ".len() + 128);
}

#[test]
fn targeted_fixes_produce_valid_syntax() {
    for (src, code) in [
        ("fn f() {}", "E_PARSE_MISSING_RETURN_TYPE"),
        ("fn f() -> void { let x: i64; }", "E_PARSE_LET_NEEDS_INIT"),
        ("fn f() -> void { x++; }", "E_PARSE_NO_INCREMENT"),
        ("fn f() -> i64 { 1 }", "E_PARSE_TAIL_EXPR"),
        ("fn f() -> void { update_point; }", "E_NO_UPDATE_POINT_STMT"),
        ("fn f() -> void { g(&x, &mut y); }", "E_NO_REFERENCE_TYPES"),
        ("fn f(x: &mut i64) -> void {}", "E_NO_REFERENCE_TYPES"),
        ("fn f(x: *i64) -> void {}", "E_NO_REFERENCE_TYPES"),
        ("fn f(x: inout i64) -> void {}", "E_BORROW_ESCAPE"),
        ("cell c { state: T, }", "E_PARSE_CELL_MEMBER_SEP"),
        ("fn f() -> void { if P { x: 1 }.x == a {} }", "E_PARSE_STRUCT_LITERAL_IN_COND"),
        ("/* note */ struct S {}", "E_LEX_BLOCK_COMMENT"),
    ] {
        let (_, diagnostics) = parse_program(src, "diagnostic.zorn");
        assert!(!diagnostics.is_empty(), "{src}");
        let mut fixes: Vec<_> = diagnostics.iter().flat_map(|diag| {
            assert_eq!(diag.code, code, "{src}: {diagnostics:?}");
            assert!(!diag.fixes.is_empty(), "{src}");
            &diag.fixes
        }).collect();
        fixes.sort_by_key(|fix| std::cmp::Reverse(fix.span.start));
        let mut fixed = src.to_owned();
        for fix in fixes {
            fixed.replace_range(fix.span.start..fix.span.end, &fix.replacement);
        }
        let (program, errors) = parse_program(&fixed, "diagnostic.zorn");
        assert!(program.is_some(), "{src} fixed as {fixed}: {errors:?}");
    }
}

#[test]
fn recovers_at_statement_and_item_boundaries() {
    let source = "fn f() -> void { log(\"é\"); let a; update_point; }\nstruct _\nfn g() { x++; }\nfn h() -> i64 { return 0b102; }";
    let (_, diagnostics) = parse_program(source, "recovery.zorn");
    assert_eq!(diagnostics.iter().map(|diag| diag.code).collect::<Vec<_>>(), [
        "E_PARSE_LET_NEEDS_INIT", "E_NO_UPDATE_POINT_STMT", "E_PARSE_UNEXPECTED_TOKEN",
        "E_PARSE_MISSING_RETURN_TYPE", "E_PARSE_NO_INCREMENT", "E_LEX_BAD_NUMBER",
    ]);
    let span = &diagnostics[0].span;
    assert_eq!(&source[span.start..span.end], ";");
    assert_eq!((span.line, span.col, span.end_line, span.end_col), (1, 33, 1, 34));
}

#[test]
fn match_arm_recovery_keeps_following_statements_in_the_block() {
    let (_, diagnostics) = parse_program("fn f() -> void { match v { _ -> {} } let y; }", "match.zorn");
    assert_eq!(diagnostics.iter().map(|diag| diag.code).collect::<Vec<_>>(),
        ["E_PARSE_UNEXPECTED_TOKEN", "E_PARSE_LET_NEEDS_INIT"]);
}

#[test]
fn dispatch_requires_a_direct_field_and_named_unit_variant_arms() {
    for body in [
        "cb { E::A => f }",
        "cb.target.field { E::A => f }",
        "(cb.target) { E::A => f }",
        "cb[0].target { E::A => f }",
        "cb.target {}",
        "cb.target { _ => f }",
        "cb.target { None => f }",
        "cb.target { A => f }",
        "cb.target { E::A(_) => f }",
        "cb.target { E#12345678::A => f }",
        "cb.target { E::A => f() }",
        "cb.target { E::A => f E::B => g }",
        "cb.target { E::A => f,, }",
    ] {
        let source = format!("fn apply(cb: Capture) -> void dispatch {body}");
        let (program, diagnostics) = parse_program(&source, "dispatch.zorn");
        assert!(program.is_none(), "{body}");
        assert_eq!(diagnostics[0].code, "E_PARSE_UNEXPECTED_TOKEN", "{body}: {diagnostics:?}");
    }
}

#[test]
fn a_bare_payload_constructor_is_not_a_call_statement() {
    let source = "enum E { V(i64) } fn f(x: i64) -> void { E::V(x); }";
    let (program, diagnostics) = parse_program(source, "payload.zorn");
    assert!(program.is_none());
    assert_eq!(diagnostics[0].code, "E_PARSE_EXPR_STMT");
    let span = &diagnostics[0].span;
    assert_eq!(&source[span.start..span.end], "E::V(x)");

    let (expr, diagnostics) = parse_expr("E::V(x,)", "payload.zorn");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert!(matches!(expr.unwrap().kind, zorn_syntax::ExprKind::VariantPayload(..)));
}

#[test]
fn dispatch_limits_bound_generated_calls_without_changing_normal_signatures() {
    let source = |params, arms, name_len| {
        let name = "p".repeat(name_len);
        let mut params: Vec<_> = (1..params).map(|i| format!("p{i}: i64")).collect();
        params.insert(0, format!("{name}: Capture"));
        let arms: Vec<_> = (0..arms).map(|i| format!("E::V{i} => target{i}")).collect();
        format!("fn apply({}) -> void dispatch {name}.target {{ {} }}", params.join(", "), arms.join(", "))
    };
    let (program, diagnostics) = parse_program(source(32, 64, 256), "dispatch.zorn");
    assert!(program.is_some(), "{diagnostics:?}");
    let long_name = "p".repeat(257);
    for (params, arms, name_len, kind, limit, token) in [
        (32, 65, 256, "arms", 64, "E"),
        (33, 64, 256, "params", 32, "p32"),
        (32, 64, 257, "param_name_bytes", 256, long_name.as_str()),
    ] {
        let source = source(params, arms, name_len);
        let (program, diagnostics) = parse_program(&source, "dispatch.zorn");
        assert!(program.is_none());
        let diag = &diagnostics[0];
        assert_eq!(diag.code, "E_DISPATCH_LIMIT", "{diagnostics:?}");
        assert_eq!(diag.details, serde_json::json!({"kind": kind, "limit": limit}));
        assert_eq!(&source[diag.span.start..diag.span.end], token);
        if kind == "arms" { assert_eq!(diag.span.start, source.find("E::V64").unwrap()); }
    }
    let ordinary = source(33, 65, 257);
    let (signature, _) = ordinary.split_once(" dispatch ").unwrap();
    let (program, diagnostics) = parse_program(format!("{signature} {{}}"), "ordinary.zorn");
    assert!(program.is_some(), "{diagnostics:?}");
}

#[test]
fn deterministic_token_mutations_never_panic() {
    let sources = [include_str!("fmt/counter.zorn"), include_str!("fmt/patch_v2.zorn"), include_str!("fmt/wrap-input.zorn")];
    let tokens: Vec<_> = sources.iter().map(|source| {
        lex(source, "mutation.zorn").0.into_iter().filter(|token| token.span.start < token.span.end)
            .map(|token| token.span).collect::<Vec<_>>()
    }).collect();
    let mut random = 0x1829_8468u32;
    for i in 0..5_000 {
        random ^= random << 13;
        random ^= random >> 17;
        random ^= random << 5;
        let src = sources[i % sources.len()];
        let spans = &tokens[i % sources.len()];
        let index = random as usize % (spans.len() - 1);
        let (a, b) = (&spans[index], &spans[index + 1]);
        let mut mutant = src.to_owned();
        match (i / sources.len()) % 3 {
            0 => mutant.replace_range(a.start..a.end, ""),
            1 => mutant.insert_str(a.end, &src[a.start..a.end]),
            _ => {
                mutant.replace_range(b.start..b.end, &src[a.start..a.end]);
                mutant.replace_range(a.start..a.end, &src[b.start..b.end]);
            }
        }
        let (program, diagnostics) = parse_program(&mutant, "mutation.zorn");
        assert_eq!(program.is_some(), diagnostics.is_empty(), "mutation {i}: {diagnostics:?}");
        for error in diagnostics {
            assert!(zorn_syntax::DIAG_CODES.iter().any(|info| info.code == error.code), "{error:?}");
            assert!(!error.message.trim().is_empty(), "{error:?}");
            assert_eq!(error.span.file.as_ref(), "mutation.zorn");
            assert!(mutant.get(error.span.start..error.span.end).is_some(), "{error:?}");
        }
    }
}

#[test]
fn eval_exec_and_canonical_span_map() {
    assert!(parse_expr("a + 2", "eval.zorn").0.is_some());
    let (unit, diagnostics) = parse_stmts("let mut x = 1; x += 2; // 尾\n// end\n", "exec.zorn");
    let unit = unit.unwrap();
    assert!(diagnostics.is_empty());
    assert_eq!(unit.kind.len(), 2);
    assert_eq!(unit.trivia.end.len(), 1);

    let src = "// café\nfn f()->void{print(in \"é\", 3);}";
    let program = parse_program(src, "source.zorn").0.unwrap();
    let (text, map) = fmt_program_spanned(&program);
    let entries: Vec<_> = map.entries.iter().filter(|entry| matches!(entry.kind, SpanKind::Item | SpanKind::Statement | SpanKind::Expression))
        .map(|entry| (entry.kind, &text[entry.output.start..entry.output.end])).collect();
    assert_eq!(entries, [
        (SpanKind::Item, "fn f() -> void {\n    print(in \"é\", 3);\n}"),
        (SpanKind::Statement, "print(in \"é\", 3);"),
        (SpanKind::Expression, "print(in \"é\", 3)"),
        (SpanKind::Expression, "\"é\""),
        (SpanKind::Expression, "3"),
    ]);
    let literal = map.entries.last().unwrap();
    assert_eq!(&src[literal.source.start..literal.source.end], "3");
    let span = &literal.output;
    assert_eq!((span.line, span.col, span.end_line, span.end_col), (3, 19, 3, 20));
}
