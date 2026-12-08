//! Composition of named libraries into one program (DESIGN.md §10.6.6).

use zorn_syntax::{Diagnostic, FileKind, ItemKind, Program, ProjectUnit, fmt_program, parse_modules, parse_program,
    resolve_module_calls};

fn unit(name: Option<&str>, members: &[(&str, &str)], libraries: &[usize]) -> ProjectUnit {
    ProjectUnit {
        name: name.map(str::to_owned),
        members: members.iter().map(|(label, text)| (label.to_string(), text.as_bytes().to_vec())).collect(),
        libraries: libraries.to_vec(),
        commands: false,
        element_type: None,
    }
}

fn compose(units: &[ProjectUnit]) -> Program {
    let (program, diagnostics) = parse_modules(units, 0);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    program.unwrap()
}

fn errors(units: &[ProjectUnit]) -> Vec<Diagnostic> {
    let (program, diagnostics) = parse_modules(units, 0);
    assert!(program.is_none() && !diagnostics.is_empty());
    diagnostics
}

const TEXT: &str = "/// Counts words.\npub fn count(spaces: u64) -> u64 {\n    return helper(spaces);\n}\n\n\
    fn helper(spaces: u64) -> u64 {\n    return spaces + 1;\n}\n\npub enum Kind {\n    Word(u64),\n    Blank,\n}\n";
const NUMS: &str = "// numbers\nimport text;\n\npub fn big(n: u64) -> bool {\n    return helper(n);\n}\n\n\
    fn helper(n: u64) -> bool {\n    return n > text::count(2);\n}\n";
const MAIN: &str = "import nums;\nimport text;\n\nfn helper() -> u64 {\n    return text::count(4);\n}\n\n\
    let k = text::Kind::Word(helper());\nmatch k {\n    text::Kind::Word(n) => {\n        if nums::big(n) {\n            println(\"big\");\n        }\n    }\n    text::Kind::Blank => {}\n}\n";

fn graph(text_label: &str) -> Vec<ProjectUnit> {
    vec![
        unit(None, &[("app/main.zorn", MAIN)], &[1, 2]),
        unit(Some("nums"), &[("app/../nums/nums.zorn", NUMS)], &[2]),
        unit(Some("text"), &[(text_label, TEXT)], &[]),
    ]
}

#[test]
fn private_helpers_of_two_libraries_and_the_root_do_not_collide() {
    let program = compose(&graph("app/../text/text.zorn"));
    let expected = "/// Counts words.\npub fn text::count(spaces: u64) -> u64 {\n    return text::helper(spaces);\n}\n\n\
        fn text::helper(spaces: u64) -> u64 {\n    return spaces + 1;\n}\n\npub enum text::Kind {\n    Word(u64),\n    Blank,\n}\n\n\
        // numbers\npub fn nums::big(n: u64) -> bool {\n    return nums::helper(n);\n}\n\n\
        fn nums::helper(n: u64) -> bool {\n    return n > text::count(2);\n}\n\n\
        fn helper() -> u64 {\n    return text::count(4);\n}\n\n\
        let k = text::Kind::Word(helper());\nmatch k {\n    text::Kind::Word(n) => {\n        if nums::big(n) {\n            println(\"big\");\n        }\n    },\n    text::Kind::Blank => {},\n}\n";
    // `nums` is imported first but imports `text`: modules come in depth-first post-order.
    assert_eq!(fmt_program(&program), expected);
    let FileKind::Program(items) = &program.kind else { panic!() };
    assert!(!items.iter().any(|item| matches!(item.kind, ItemKind::Import(_))));
    // Member-local locations survive composition.
    assert_eq!(items[0].span.file.as_ref(), "app/../text/text.zorn");
    assert_eq!(items[3].span.file.as_ref(), "app/../nums/nums.zorn");
}

#[test]
fn the_canonical_text_reparses_to_the_composed_tree() {
    let mut program = compose(&graph("app/../text/text.zorn"));
    resolve_module_calls(&mut program);
    let (reparsed, diagnostics) = parse_program(fmt_program(&program), "packed.zorn");
    assert!(diagnostics.is_empty());
    let mut reparsed = reparsed.unwrap();
    assert_ne!(reparsed, program, "`m::f(e)` reparses as a payload variant until it is resolved");
    resolve_module_calls(&mut reparsed);
    assert_eq!(reparsed, program);
}

#[test]
fn dispatch_targets_resolve_in_their_module_and_roundtrip_as_calls() {
    let source = "pub enum Target { Add }\n\
        pub struct Capture { tag: Target }\n\
        pub fn apply(cb: Capture) -> i64 dispatch cb.tag { Target::Add => add }\n\
        fn add(cb: Capture) -> i64 { return 7; }\n";
    let root = "import routes;\nfn apply(cb: routes::Capture) -> i64 dispatch cb.tag { routes::Target::Add => routes::apply }\n";
    let program = compose(&[unit(None, &[("main.zorn", root)], &[1]), unit(Some("routes"), &[("routes.zorn", source)], &[])]);
    let formatted = fmt_program(&program);
    assert!(formatted.contains("routes::Target::Add => {\n            return routes::add(cb);"));
    assert!(formatted.contains("routes::Target::Add => {\n            return routes::apply(cb);"));
    let (reparsed, diagnostics) = parse_program(formatted, "packed.zorn");
    let mut reparsed = reparsed.unwrap_or_else(|| panic!("{diagnostics:#?}"));
    resolve_module_calls(&mut reparsed);
    assert_eq!(reparsed, program);
}

#[test]
fn identity_does_not_depend_on_where_a_library_is_checked_out() {
    assert_eq!(compose(&graph("app/../text/text.zorn")), compose(&graph("/elsewhere/checkout/lib/text.zorn")));
}

#[test]
fn imports_must_name_a_listed_library_and_every_used_module_must_be_imported() {
    let unlisted = errors(&[unit(None, &[("m.zorn", "import text;\nprintln(\"x\");\n")], &[])]);
    assert_eq!(unlisted[0].code, "E_IMPORT_MISSING");
    assert_eq!((unlisted[0].span.line, unlisted[0].span.col), (1, 8));
    assert_eq!(unlisted[0].details["module"], "text");

    let mut units = graph("text.zorn");
    units[0] = unit(None, &[("m.zorn", "import nums;\nif nums::big(text::count(1)) { println(\"x\"); }\n")], &[1, 2]);
    let unused = errors(&units);
    assert_eq!(unused.len(), 1, "{unused:#?}");
    assert_eq!((unused[0].code, unused[0].span.col), ("E_IMPORT_MISSING", 14));
    assert_eq!(unused[0].details["module"], "text");
    assert_eq!(unused[0].details["available"], serde_json::json!(["nums"]));
}

#[test]
fn an_import_that_closes_a_cycle_is_reported_once_with_the_cycle() {
    let units = [
        unit(None, &[("m.zorn", "import a;\nif a::f() == 1 { println(\"x\"); }\n")], &[1]),
        unit(Some("a"), &[("a.zorn", "import b;\npub fn f() -> u64 { return b::g(); }\n")], &[2]),
        unit(Some("b"), &[("b.zorn", "import a;\npub fn g() -> u64 { return a::f(); }\n")], &[1]),
    ];
    let cycle = errors(&units);
    assert_eq!(cycle.len(), 1, "{cycle:#?}");
    assert_eq!(cycle[0].code, "E_IMPORT_CYCLE");
    assert_eq!(cycle[0].span.file.as_ref(), "b.zorn");
    assert_eq!(cycle[0].details["cycle"], serde_json::json!(["a", "b", "a"]));
}

#[test]
fn a_library_contains_only_structs_enums_and_free_functions() {
    let source = "cell C { state: S; }\nfn C.init() -> S { return S {}; }\nextern \"C\" fn zorn_x() -> void;\nfn other::f() -> void {}\nprintln(\"x\");\n";
    let units = [unit(None, &[("m.zorn", "import bad;\nprintln(\"y\");\n")], &[1]), unit(Some("bad"), &[("bad.zorn", source)], &[])];
    let items: Vec<_> = errors(&units).iter().map(|d| (d.code, d.span.line, d.details["item"].as_str().unwrap().to_owned())).collect();
    assert_eq!(items, [("E_MODULE_ITEM", 1, "cell".into()), ("E_MODULE_ITEM", 2, "cell_function".into()),
        ("E_MODULE_ITEM", 3, "extern".into()), ("E_MODULE_ITEM", 4, "qualified_name".into()), ("E_MODULE_ITEM", 5, "main".into())]);
    // The root may not claim a module's namespace either.
    let root = errors(&[unit(None, &[("m.zorn", "fn text::f() -> void {}\nprintln(\"y\");\n")], &[])]);
    assert_eq!((root[0].code, root[0].details["item"].as_str()), ("E_MODULE_ITEM", Some("qualified_name")));
}

#[test]
fn import_comments_are_carried_and_unimported_libraries_contribute_nothing() {
    let units = [
        unit(None, &[("m.zorn", "// about the import\nimport text;\n// main\nif text::count(1) > 0 { println(\"x\"); }\n")], &[1, 2]),
        unit(Some("text"), &[("t.zorn", TEXT)], &[]),
        unit(Some("unused"), &[("u.zorn", "pub fn f() -> void {}\n")], &[]),
    ];
    let text = fmt_program(&compose(&units));
    assert!(text.contains("// about the import\n// main\nif text::count(1) > 0"), "{text}");
    assert!(!text.contains("unused::"), "{text}");
}

#[test]
fn a_v1_project_composes_as_before() {
    let members = [("a.zorn", "struct S {\n    n: i64,\n}\n"), ("b.zorn", "// tail\n")];
    let (program, diagnostics) = zorn_syntax::parse_project(members);
    assert!(diagnostics.is_empty());
    assert_eq!(fmt_program(&program.unwrap()), "struct S {\n    n: i64,\n}\n// tail\n");
}

#[test]
fn a_declaration_cannot_share_the_name_of_a_module_in_scope() {
    let units = [
        unit(None, &[("m.zorn", "import text;\nif text::count(1) > 0 { println(\"x\"); }\n")], &[1, 2]),
        unit(Some("text"), &[("t.zorn", "import util;\nenum util { A }\npub fn count(n: u64) -> u64 { return n; }\n")], &[2]),
        unit(Some("util"), &[("u.zorn", "pub fn f() -> void {}\n")], &[]),
    ];
    let duplicate = errors(&units);
    assert_eq!((duplicate[0].code, duplicate[0].span.file.as_ref(), duplicate[0].span.line), ("E_DUPLICATE_DEF", "t.zorn", 2));
    assert_eq!(duplicate[0].details["module"], "util");
}
