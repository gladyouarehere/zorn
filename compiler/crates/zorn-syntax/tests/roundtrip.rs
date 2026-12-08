use zorn_syntax::{
    BinaryOp, Comment, ExprKind, FileKind, ItemKind, Mode, Program, Span, StmtKind, UnaryOp, fmt_expr,
    fmt_program, parse_expr, parse_program,
};

fn parse(source: &str) -> Program {
    let (program, diagnostics) = parse_program(source, "roundtrip.zorn");
    assert!(diagnostics.is_empty(), "{diagnostics:#?}\n{source}");
    program.expect("program without diagnostics")
}

fn roundtrip(source: &str) -> String {
    let original = parse(source);
    let formatted = fmt_program(&original);
    let reparsed = parse(&formatted);
    assert_eq!(reparsed, original, "{formatted}");
    assert_eq!(fmt_program(&reparsed), formatted);
    formatted
}

#[test]
fn dispatch_expands_to_a_match_with_forwarded_modes_and_authored_spans() {
    let source = r#"fn apply(in cb: ops::Transform, x: i64, move data: Bytes, inout out: i64) caps [log] -> i64
// before dispatch
dispatch cb. // selector
target { // before arm
    /// arm docs
    ops::Targets::Add => // before target
        add // arm tail
    // before comma
    , // after comma
    Targets::Sub => ops::sub,
    // before close
} // function tail
"#;
    let expected = r#"fn apply(in cb: ops::Transform, x: i64, move data: Bytes, inout out: i64) caps [log] -> i64 {
    // before dispatch
    // selector
    match cb.target {
        // before arm
        /// arm docs
        // before target
        ops::Targets::Add => {
            return add(in cb, x, move data, inout out);
        }, // arm tail
        // before comma
        // after comma
        Targets::Sub => {
            return ops::sub(in cb, x, move data, inout out);
        },
        // before close
    }
} // function tail
"#;
    assert_eq!(roundtrip(source), expected);

    let program = parse(source);
    let FileKind::Program(items) = &program.kind else { panic!("program") };
    let ItemKind::Function(function) = &items[0].kind else { panic!("function") };
    let StmtKind::Match { value, arms } = &function.body.kind[0].kind else { panic!("match") };
    let text = |span: &Span| &source[span.start..span.end];
    assert_eq!(text(&value.span), "cb. // selector\ntarget");
    let arm = &arms.kind[1];
    assert_eq!(text(&arm.span), "Targets::Sub => ops::sub");
    let StmtKind::Return(Some(call)) = &arm.kind.1.kind[0].kind else { panic!("return") };
    assert_eq!(text(&call.span), "ops::sub");
    let ExprKind::Call(_, args) = &call.kind else { panic!("call") };
    let ExprKind::Move(place) = &args[2].value.kind else { panic!("move expression") };
    assert_eq!(text(&place.span), "data");
    for (i, (name, mode)) in [("cb", Mode::In), ("x", Mode::Value), ("data", Mode::Value), ("out", Mode::InOut)].into_iter().enumerate() {
        assert_eq!(args[i].mode, mode);
        assert_eq!(text(&args[i].value.span), name);
        assert_eq!(&args[i].value.span, items[0].part(i).unwrap());
    }
}

#[test]
fn dispatch_in_a_patch_roundtrips_as_void_call_statements() {
    let source = "patch counter base #12345678 {\n\
        fn dispatch(dispatch: Cb) -> void dispatch dispatch.target { ops::Tag::Log => ops::emit }\n\
        }\n";
    let expected = r#"patch counter base #12345678 {
    fn dispatch(dispatch: Cb) -> void {
        match dispatch.target {
            ops::Tag::Log => {
                ops::emit(dispatch,);
            },
        }
    }
}
"#;
    assert_eq!(roundtrip(source), expected);
}

#[test]
fn design_examples_are_byte_identical() {
    for source in [include_str!("fmt/counter.zorn"), include_str!("fmt/patch_v2.zorn")] {
        assert_eq!(roundtrip(source), source);
    }
}

#[test]
fn long_calls_and_literals_wrap() {
    assert_eq!(
        roundtrip(include_str!("fmt/wrap-input.zorn")),
        include_str!("fmt/wrap.zorn"),
    );
}

#[test]
fn call_width_counts_the_statement_semicolon() {
    let arg = "x".repeat(85);
    let fits = format!("fn width() -> Thing {{\n    return f({arg});\n}}\n");
    assert_eq!(roundtrip(&fits), fits);

    let arg = arg + "x";
    let over = format!("fn width() -> Thing {{\n    return f({arg});\n}}\n");
    let wrapped = format!("fn width() -> Thing {{\n    return f(\n        {arg},\n    );\n}}\n");
    assert_eq!(roundtrip(&over), wrapped);
}

#[test]
fn declarations_control_flow_and_migration_forms_roundtrip() {
    roundtrip(r#"
struct Node { state: Option<Handle<Node>>, base: [u8; 2], handles: Arena<Node> }
enum Kind { First, Last }
extern "C" fn zorn_log_str(in msg: str) caps [log] -> void;
fn cell_name.run(in inputs: Node, inout outputs: Node, move arena: Arena<Node>, caps: bool) caps [log] -> void {
    let mut remove: [u8; 2] = [0b0000_0010u8; 2];
    for i in 0..2 {
        remove[i] <<= 1;
        outputs.base[i] = truncate<u8>(cast<u16>(remove[i]));
    }
    for h in handles(in arena) {
        visit(in inputs, inout outputs, arena[h].state);
    }
    if (Node { base: [1, 2], ..inputs }).base[0] == 1 {
        while caps { break; }
    } else if false {
        assert !caps;
    } else {
        match Some(1) {
            Some(invariant) => { assert invariant > 0; },
            None => { return; },
            _ => { assert false; },
        }
    }
    match Kind::First { Kind::First => {}, Kind::Last => {} }
    zorn_log_str(in "é\n\t\r\\\"\0\x41\u{1f642}");
    consume(move arena, None, 0xFE_EDu32, 1.25e-3f32);
}
"#);
    roundtrip(r#"
patch counter base #4be1c0a7 {
    enum Choice { First }
    extern "C" fn zorn_log_str(in text: str) caps [log] -> void;
    state: CounterState;
    caps: [log];
    remove invariants;
    remove fn counter.destroy;
    remove struct Obsolete;
    remove enum Status;
    remove extern zorn_clock_now_ns;
    migrate CounterState#9f3a8c12 -> CounterState (old) {
        let copy: CounterState#9f3a8c12 = old;
        match Choice#abcdef01::First { Choice#abcdef01::First => {} }
        let child = migrate(in copy.child);
        return CounterState { ..old };
    }
}
"#);
}

#[test]
fn precedence_and_associativity_preserve_expression_shape() {
    use BinaryOp::*;

    let source = "a || b && c == d | e ^ f & g << h + i * -j.k[l]";
    let (expr, diagnostics) = parse_expr(source, "precedence.zorn");
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let expr = expr.unwrap();
    let mut current = &expr;
    for (expected, name) in [Or, And, Eq, BitOr, BitXor, BitAnd, Shl, Add, Mul]
        .into_iter()
        .zip(["a", "b", "c", "d", "e", "f", "g", "h", "i"])
    {
        let ExprKind::Binary(op, lhs, rhs) = &current.kind else {
            panic!("expected {expected:?}, found {current:?}");
        };
        assert_eq!(*op, expected);
        assert_eq!(lhs.kind, ExprKind::Name(name.into()));
        current = rhs;
    }
    let ExprKind::Unary(UnaryOp::Neg, operand) = &current.kind else {
        panic!("expected unary negation, found {current:?}");
    };
    let ExprKind::Index(base, index) = &operand.kind else {
        panic!("expected index, found {operand:?}");
    };
    assert!(matches!(&base.kind, ExprKind::Field(owner, field)
        if matches!(&owner.kind, ExprKind::Name(name) if name == "j") && field == "k"));
    assert_eq!(index.kind, ExprKind::Name("l".into()));
    assert_eq!(fmt_expr(&expr), source);

    for (source, canonical) in [
        ("(a - b) - c", "a - b - c"),
        ("a - (b - c)", "a - (b - c)"),
        ("(a & b) == c", "a & b == c"),
        ("a & (b == c)", "a & (b == c)"),
    ] {
        let (expr, diagnostics) = parse_expr(source, "precedence.zorn");
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        assert_eq!(fmt_expr(&expr.unwrap()), canonical);
    }
}

#[test]
fn unicode_trivia_stays_attached_and_formatted_positions_use_utf8() {
    let source = concat!(
        "// πρόλογος\n",
        "/// 文書\n",
        "fn report() -> void {\n",
        "// entrée\n",
        "log(in \"é\"); // 尾\n",
        "// முடிவு\n",
        "} // τέλος\n",
    );
    let expected = concat!(
        "// πρόλογος\n",
        "/// 文書\n",
        "fn report() -> void {\n",
        "    // entrée\n",
        "    log(in \"é\"); // 尾\n",
        "    // முடிவு\n",
        "} // τέλος\n",
    );
    let formatted = roundtrip(source);
    assert_eq!(formatted, expected);

    let FileKind::Program(items) = parse(&formatted).kind else {
        panic!("program");
    };
    let item = &items[0];
    let ItemKind::Function(function) = &item.kind else {
        panic!("function");
    };
    assert_eq!(
        item.trivia.leading,
        [Comment::Line(" πρόλογος".into()), Comment::Doc(" 文書".into())],
    );
    assert_eq!(item.trivia.trailing, Some(Comment::Line(" τέλος".into())));
    assert_eq!(function.body.trivia.end, [Comment::Line(" முடிவு".into())]);
    let stmt = &function.body.kind[0];
    assert_eq!(stmt.trivia.leading, [Comment::Line(" entrée".into())]);
    assert_eq!(stmt.trivia.trailing, Some(Comment::Line(" 尾".into())));
    let StmtKind::Call(call) = &stmt.kind else {
        panic!("call statement");
    };
    let ExprKind::Call(_, args) = &call.kind else {
        panic!("call expression");
    };
    let span = &args[0].value.span;
    let start = expected.find('"').unwrap();
    assert_eq!((span.start, span.end), (start, start + 4));
    assert_eq!((span.line, span.col, span.end_line, span.end_col), (5, 12, 5, 15));
}

#[test]
fn comments_before_separators_and_terminal_content_cr_are_preserved() {
    let source = "struct S {\n    n: i64 // after field\n    ,\n}\n// end\r";
    assert_eq!(
        roundtrip(source),
        "struct S {\n    n: i64, // after field\n}\n// end\r\r\n",
    );
}

#[test]
fn nul_is_rejected_in_verbatim_comments_but_preserved_in_string_values() {
    for prefix in ["// ", "/// "] {
        let source = format!("fn f() -> void {{}}\n{prefix}é\0tail\n");
        let (program, diagnostics) = parse_program(&source, "nul.zorn");
        assert!(program.is_none());
        let [d] = diagnostics.as_slice() else { panic!("{diagnostics:?}") };
        assert_eq!(d.code, "E_LEX_UNEXPECTED_CHAR");
        assert_eq!(&source[d.span.start..d.span.end], "\0");
        assert_eq!((d.span.line, d.span.col), (2, prefix.len() + 2));
    }
    assert_eq!(roundtrip("fn f() -> void { log(in \"a\0b\"); }"),
               "fn f() -> void {\n    log(in \"a\\0b\");\n}\n");
}

#[test]
fn payload_variants_format_without_inner_spaces() {
    let messy = "enum   Reply { Ok( i64 ) , Err(usize), Empty }\nfn f(r: Reply) -> i64 { match move r { Reply::Ok( n ) => { return n; }, Reply::Err(_) => { return 0; }, Reply::Empty => { return Reply :: Ok ( 1 + 2 ); }, } }\n";
    let canonical = "enum Reply {\n    Ok(i64),\n    Err(usize),\n    Empty,\n}\n\nfn f(r: Reply) -> i64 {\n    match move r {\n        Reply::Ok(n) => {\n            return n;\n        },\n        Reply::Err(_) => {\n            return 0;\n        },\n        Reply::Empty => {\n            return Reply::Ok(1 + 2);\n        },\n    }\n}\n";
    assert_eq!(fmt_program(&parse(messy)), canonical);
    assert_eq!(roundtrip(canonical), canonical);
    // A unit variant keeps its JSON string form; a payload variant is an object (DESIGN.md §10.6.3).
    let FileKind::Program(items) = parse(canonical).kind else { panic!("program") };
    let ItemKind::Enum(e) = &items[0].kind else { panic!("enum") };
    let json = serde_json::to_value(&e.variants).unwrap();
    assert_eq!(json[2]["kind"], "Empty");
    assert_eq!(json[0]["kind"]["name"], "Ok");
    assert_eq!(json[0]["kind"]["payload"]["kind"]["value"], "i64");
}
