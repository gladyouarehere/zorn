//! Composition of ordered project members (DESIGN.md §10.1), compared against
//! a single-file oracle that holds the same declarations in the same order.

use std::fmt::Write as _;
use std::sync::Arc;

use zorn_syntax::{
    CellMemberKind, Comment, Diagnostic, FileKind, ItemKind, Program, Span, compose_program, fmt_program,
    fmt_program_spanned, lex, parse_program, parse_project,
};

fn project(members: &[(&str, &str)]) -> Program {
    let (program, diagnostics) = parse_project(members.iter().copied());
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    program.expect("project without diagnostics")
}

fn rejected(members: &[(&str, &str)]) -> Vec<Diagnostic> {
    let (program, diagnostics) = parse_project(members.iter().copied());
    assert!(program.is_none(), "expected a rejected project");
    assert!(!diagnostics.is_empty());
    diagnostics
}

/// The single-file equivalent: members in order, each ending its last line.
fn oracle_source(members: &[(&str, &str)]) -> String {
    let mut text = String::new();
    for (_, source) in members {
        text.push_str(source);
        if !source.is_empty() && !source.ends_with('\n') {
            text.push('\n');
        }
    }
    text
}

fn oracle(members: &[(&str, &str)]) -> Program {
    let source = oracle_source(members);
    let (program, diagnostics) = parse_program(&source, "oracle.zorn");
    assert!(diagnostics.is_empty(), "{diagnostics:#?}\n{source}");
    program.unwrap()
}

/// Equal structural AST (items and trivia) and byte-identical rendering, and
/// the rendering is a fixed point of the single-file parser.
fn assert_matches_oracle(members: &[(&str, &str)]) -> (Program, String) {
    let composed = project(members);
    let single = oracle(members);
    assert_eq!(composed, single);
    let text = fmt_program(&composed);
    assert_eq!(text, fmt_program(&single));
    let (reparsed, diagnostics) = parse_program(&text, "packed.zorn");
    assert!(diagnostics.is_empty(), "{diagnostics:#?}\n{text}");
    assert_eq!(reparsed.unwrap(), composed, "{text}");
    (composed, text)
}

fn items(program: &Program) -> &[zorn_syntax::Item] {
    match &program.kind {
        FileKind::Program(items) => items,
        FileKind::Patch(_) => panic!("expected a program"),
    }
}

fn line(text: &str) -> Comment { Comment::Line(format!(" {text}")) }

fn slice<'a>(members: &[(&'a str, &'a str)], span: &Span) -> &'a str {
    let (_, source) = members.iter().find(|(file, _)| *file == span.file.as_ref()).expect("span names a member");
    &source[span.start..span.end]
}

/// The 1-based line and Unicode-scalar column of a byte offset.
fn position(source: &str, offset: usize) -> (usize, usize) {
    let before = &source[..offset];
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().unwrap().chars().count() + 1;
    (line, col)
}

fn assert_at(span: &Span, file: &str, source: &str, start: usize, end: usize) {
    assert_eq!((span.file.as_ref(), span.start, span.end), (file, start, end), "{span:?}");
    assert_eq!((span.line, span.col), position(source, start), "{span:?}");
    assert_eq!((span.end_line, span.end_col), position(source, end), "{span:?}");
}

#[test]
fn long_member_label_is_shared_by_tokens_diagnostics_and_tree_spans() {
    let file = format!("{}member.zorn", "deep-dir/".repeat(160));
    let prefix = "// café 🙂\n";
    let mut source = prefix.to_owned();
    for i in 0..256 { writeln!(&mut source, "struct S{i} {{ x: u8 }}").unwrap(); }
    let valid_len = source.len();
    source.push_str("fn probe() -> void { log(\"café 🙂\"); @");

    let (tokens, errors) = lex(&source, &file);
    let [error] = errors.as_slice() else { panic!("{errors:?}") };
    assert_eq!(error.code, "E_LEX_UNEXPECTED_CHAR");
    assert_at(&error.span, &file, &source, source.len() - 1, source.len());
    assert!(tokens.len() > 1_000);
    assert!(tokens.iter().all(|token| Arc::ptr_eq(&token.span.file, &error.span.file)));

    source.truncate(valid_len);
    let program = project(&[(&file, &source)]);
    let item_span = &items(&program)[0].span;
    assert_at(item_span, &file, &source, prefix.len(), source.find('}').unwrap() + 1);
    let (_, spans) = fmt_program_spanned(&program);
    assert!(spans.entries.len() > 256);
    assert!(spans.entries.iter().all(|entry| Arc::ptr_eq(&entry.source.file, &program.span.file)
        && Arc::ptr_eq(&entry.output.file, &program.span.file)));
}

const TYPES: &str = "// Work queue for the example cell.\n// Header, second line.\n\n/// One queued job.\nstruct Job { id: u64, weight: u32 } // inline on Job\n\nenum Priority { Low, High }\n// unattached at the end of the types member\n";
const NOTES: &str = "// a comment-only member\n\n/// and a doc comment\n";
const CELL: &str = "// leading comment of the cell\ncell queue {\n    state: Job; // inline on state\n    caps: [];\n}\n\nfn queue.init() -> Job {\n    return Job { id: 0, weight: 1 }; // inline on return\n} // inline after init\n// footer, first line\n// footer, second line";

#[test]
fn headers_inline_comments_empty_members_and_footer_match_the_oracle() {
    let members = [("types.zorn", TYPES), ("empty.zorn", ""), ("notes.zorn", NOTES), ("blank.zorn", "\n\n"), ("cell.zorn", CELL)];
    let (composed, text) = assert_matches_oracle(&members);
    let items = items(&composed);
    assert_eq!(items.len(), 4);

    // The header stays the first item's leading comments; inline comments stay attached.
    assert_eq!(items[0].trivia.leading, [line("Work queue for the example cell."), line("Header, second line."),
        Comment::Doc(" One queued job.".into())]);
    assert_eq!(items[0].trivia.trailing, Some(line("inline on Job")));

    // Unattached end-of-file comments carry forward, across empty and comment-only
    // members, ahead of the next item's own leading comments.
    assert_eq!(items[2].trivia.leading, [line("unattached at the end of the types member"), line("a comment-only member"),
        Comment::Doc(" and a doc comment".into()), line("leading comment of the cell")]);
    let ItemKind::Cell { members: cell_members, .. } = &items[2].kind else { panic!("cell") };
    assert_eq!(cell_members[0].trivia.trailing, Some(line("inline on state")));
    assert_eq!(items[3].trivia.trailing, Some(line("inline after init")));

    // The remainder after the last item is the program footer; the final member has no newline.
    assert_eq!(composed.trivia.end, [line("footer, first line"), line("footer, second line")]);
    assert!(text.ends_with("// footer, first line\n// footer, second line\n"), "{text}");
    assert!(text.contains("struct Job {\n    id: u64,\n    weight: u32,\n} // inline on Job\n"), "{text}");
    assert!(!text.contains(".zorn"), "no source markers: {text}");
}

#[test]
fn members_without_terminal_newlines_match_the_oracle() {
    let members = [
        ("a.zorn", "struct A { x: u8 } // inline on A"),
        ("b.zorn", "// leading of B"),
        ("c.zorn", "struct B { y: u8 }"),
        ("d.zorn", "// footer without newline"),
    ];
    let (composed, _) = assert_matches_oracle(&members);
    let items = items(&composed);
    assert_eq!(items[0].trivia.trailing, Some(line("inline on A")));
    assert_eq!(items[1].trivia.leading, [line("leading of B")]);
    assert_eq!(composed.trivia.end, [line("footer without newline")]);
}

#[test]
fn trailing_end_comments_are_a_footer_and_comment_only_projects_compose() {
    let members = [("a.zorn", "struct A {}\n"), ("b.zorn", "// one\n"), ("c.zorn", ""), ("d.zorn", "// two\n")];
    let (composed, _) = assert_matches_oracle(&members);
    assert_eq!(composed.trivia.end, [line("one"), line("two")]);

    let members = [("a.zorn", "// only\n"), ("b.zorn", "")];
    let (composed, text) = assert_matches_oracle(&members);
    assert!(items(&composed).is_empty());
    assert_eq!(text, "// only\n");
}

#[test]
fn fragments_need_no_cell_and_compose_the_existing_program_kind() {
    let members = [("types.zorn", "struct S { v: i64 }\n"), ("fns.zorn", "fn twice(x: i64) -> i64 {\n    return x * 2;\n}\n")];
    let (composed, _) = assert_matches_oracle(&members);
    assert!(items(&composed).iter().all(|item| !matches!(item.kind, ItemKind::Cell { .. })));
    // The tree serializes exactly like its single-file equivalent: nothing marks members.
    assert_eq!(serde_json::to_value(&composed).unwrap(), serde_json::to_value(oracle(&members)).unwrap());
}

#[test]
fn repartitioning_complete_declarations_preserves_the_rendered_program() {
    let all = "// header\nstruct A { x: u8 } // on A\n// before B\nstruct B { y: u8 }\n\n/// doc of f\nfn f(in a: A) -> u8 {\n    return a.x;\n}\n// footer\n";
    let partitions: [&[(&str, &str)]; 5] = [
        &[("all.zorn", all)],
        &[("one/a.zorn", "// header\nstruct A { x: u8 } // on A\n// before B\n"),
          ("two/b.zorn", "struct B { y: u8 }\n\n/// doc of f\nfn f(in a: A) -> u8 {\n    return a.x;\n}\n// footer\n")],
        &[("x.zorn", "// header\nstruct A { x: u8 } // on A"), ("y.zorn", "// before B\nstruct B { y: u8 }"),
          ("z.zorn", "/// doc of f\nfn f(in a: A) -> u8 {\n    return a.x;\n}"), ("w.zorn", "// footer")],
        &[("p.zorn", "// header\n"), ("q.zorn", ""), ("r.zorn", "struct A { x: u8 } // on A\n// before B\nstruct B { y: u8 }\n/// doc of f\n"),
          ("s.zorn", "\n"), ("t.zorn", "fn f(in a: A) -> u8 {\n    return a.x;\n}\n"), ("u.zorn", "// footer\n"), ("v.zorn", "")],
        &[("renamed/first.zorn", "// header\nstruct A { x: u8 } // on A\n// before B\nstruct B { y: u8 }\n/// doc of f\nfn f(in a: A) -> u8 {\n    return a.x;\n}\n"),
          ("renamed/last.zorn", "// footer\n")],
    ];
    let reference = project(partitions[0]);
    let rendered = fmt_program(&reference);
    for members in partitions {
        let (composed, text) = assert_matches_oracle(members);
        assert_eq!(composed, reference, "{members:?}");
        assert_eq!(text, rendered, "{members:?}");
    }
}

#[test]
fn split_declarations_and_tokens_do_not_become_valid_by_concatenation() {
    // A declaration straddling two members.
    let members = [("a.zorn", "struct S {\n"), ("b.zorn", "    x: u8,\n}\n")];
    assert!(parse_program(oracle_source(&members), "oracle.zorn").1.is_empty());
    let diagnostics = rejected(&members);
    assert!(diagnostics.iter().any(|d| d.span.file.as_ref() == "a.zorn"), "{diagnostics:#?}");
    assert!(diagnostics.iter().any(|d| d.span.file.as_ref() == "b.zorn"), "{diagnostics:#?}");
    assert!(diagnostics.iter().all(|d| d.code.starts_with("E_PARSE")), "{diagnostics:#?}");

    // A token straddling two members, valid if the bytes were simply joined.
    let members = [("a.zorn", "struct S { x: u"), ("b.zorn", "8 }")];
    assert!(parse_program(members.map(|(_, s)| s).concat(), "joined.zorn").1.is_empty());
    let diagnostics = rejected(&members);
    assert!(diagnostics.iter().any(|d| d.span.file.as_ref() == "b.zorn"), "{diagnostics:#?}");

    // A function whose body is closed in the next member.
    let members = [("a.zorn", "fn f() -> void {\n    return;\n"), ("b.zorn", "}\n")];
    assert!(parse_program(oracle_source(&members), "oracle.zorn").1.is_empty());
    rejected(&members);
}

#[test]
fn diagnostics_use_member_local_bytes_and_unicode_positions_in_member_order() {
    let a = "// Übersicht ✓ — naïve\nstruct A { x: u8 } @\n";
    let b = "struct B { y: u8 }\n";
    let c = "// café 🙂\n/// ü\nstruct C { z: u8 @ }\n";
    let members = [("dir/a.zorn", a), ("b.zorn", b), ("nested/dir/c.zorn", c)];
    let diagnostics = rejected(&members);
    let lexical: Vec<_> = diagnostics.iter().filter(|d| d.code == "E_LEX_UNEXPECTED_CHAR").collect();
    assert_eq!(lexical.len(), 2, "{diagnostics:#?}");
    let at_a = a.find('@').unwrap();
    let at_c = c.find('@').unwrap();
    assert_at(&lexical[0].span, "dir/a.zorn", a, at_a, at_a + 1);
    assert_at(&lexical[1].span, "nested/dir/c.zorn", c, at_c, at_c + 1);
    assert_eq!((lexical[1].span.line, lexical[1].span.col), (3, 18));
    assert!(diagnostics.iter().all(|d| d.span.file.as_ref() != "b.zorn"));
    let files: Vec<_> = diagnostics.iter().map(|d| d.span.file.as_ref()).collect();
    let first_c = files.iter().position(|f| *f == "nested/dir/c.zorn").unwrap();
    assert!(files[..first_c].iter().all(|f| *f == "dir/a.zorn"), "member order: {files:?}");
}

#[test]
fn composed_nodes_keep_member_local_focus_parts_and_capability_anchors() {
    let a = "// Grüße 🙂\nstruct Job { id: u64 }\n";
    let b = "/// ñ\ncell queue {\n    state: Job;\n    caps: [clock, log];\n}\n";
    let c = "// é\nfn queue.step(inout s: Job, dt: f64) -> void {\n    return;\n}\nfn helper(in job: Job) caps [log] -> u64 {\n    return job.id;\n}\n";
    let members = [("src/types.zorn", a), ("src/cell.zorn", b), ("src/ops.zorn", c)];
    let composed = project(&members);
    let items = items(&composed);

    // Declaration names.
    assert_eq!(slice(&members, items[0].diagnostic_span()), "Job");
    assert_eq!(items[0].diagnostic_span().file.as_ref(), "src/types.zorn");
    assert_at(items[0].diagnostic_span(), "src/types.zorn", a, a.find("Job").unwrap(), a.find("Job").unwrap() + 3);
    assert_eq!(slice(&members, items[1].diagnostic_span()), "queue");
    assert_eq!(slice(&members, items[2].diagnostic_span()), "queue");
    assert_eq!(items[2].diagnostic_span().file.as_ref(), "src/ops.zorn");

    // Parameter-name parts.
    let params: Vec<_> = items[2].parts.as_deref().unwrap().iter().map(|span| slice(&members, span)).collect();
    assert_eq!(params, ["s", "dt"]);

    // Capability names and insertion anchors.
    let ItemKind::Cell { members: cell_members, .. } = &items[1].kind else { panic!("cell") };
    let caps = cell_members.iter().find(|m| matches!(m.kind, CellMemberKind::Caps(_))).unwrap();
    let locations = caps.cap_locations.as_deref().unwrap();
    let names: Vec<_> = locations.names.iter().map(|span| slice(&members, span)).collect();
    assert_eq!(names, ["clock", "log"]);
    assert_eq!(locations.insert.file.as_ref(), "src/cell.zorn");
    let helper = items[3].cap_locations.as_deref().unwrap();
    assert_eq!(helper.names.iter().map(|span| slice(&members, span)).collect::<Vec<_>>(), ["log"]);

    // An edit at the member-local anchor of a function without a clause takes effect.
    let insert = &items[2].cap_locations.as_deref().unwrap().insert;
    assert_eq!(insert.file.as_ref(), "src/ops.zorn");
    let edited = format!("{} caps [clock]{}", &c[..insert.start], &c[insert.end..]);
    let recomposed = project(&[members[0], members[1], ("src/ops.zorn", &edited)]);
    let ItemKind::Function(step) = &self::items(&recomposed)[2].kind else { panic!("function") };
    assert_eq!(step.signature.caps.as_deref(), Some(&["clock".to_string()][..]));
}

#[test]
fn fixes_address_the_member_that_needs_them() {
    let a = "// ✓ ü\nstruct S { v: i64 }\n";
    let b = "// naïve\ncell c {\n    state: S, // é\n}\n";
    let members = [("a.zorn", a), ("b.zorn", b)];
    let diagnostics = rejected(&members);
    let diag = diagnostics.iter().find(|d| d.code == "E_PARSE_CELL_MEMBER_SEP").expect("separator diagnostic");
    let fix = &diag.fixes[0];
    let comma = b.find(',').unwrap();
    assert_at(&fix.span, "b.zorn", b, comma, comma + 1);
    let fixed = format!("{}{}{}", &b[..fix.span.start], fix.replacement, &b[fix.span.end..]);
    let composed = project(&[("a.zorn", a), ("b.zorn", &fixed)]);
    assert_eq!(items(&composed).len(), 2);
}

#[test]
fn a_patch_member_is_rejected_at_that_member() {
    let patch = "// a patch is not a fragment\npatch c base #12345678 {\n}\n";
    let members = [("a.zorn", "struct A {}\n"), ("dir/p.zorn", patch), ("b.zorn", "struct B {}\n")];
    let diagnostics = rejected(&members);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:#?}");
    assert_eq!(diagnostics[0].code, "E_FILE_KIND");
    let start = patch.find("patch c").unwrap();
    assert_at(&diagnostics[0].span, "dir/p.zorn", patch, start, start + 5);
    assert_eq!(diagnostics[0].details, serde_json::json!({"expected": "program"}));

    // A member that mixes items and a patch keeps the parser's own diagnostic.
    let diagnostics = rejected(&[("a.zorn", "struct A {}\n"), ("m.zorn", "struct M {}\npatch c base #12345678 {}\n")]);
    assert_eq!(diagnostics.iter().map(|d| (d.code, d.span.file.as_ref(), d.span.line)).collect::<Vec<_>>(),
        [("E_FILE_KIND", "m.zorn", 2)]);

    // The composition primitive itself refuses parsed patches.
    let fragment = parse_program("struct A {}", "a.zorn").0.unwrap();
    let parsed_patch = parse_program(patch, "p.zorn").0.unwrap();
    let errors = compose_program(fragment, [parsed_patch]).unwrap_err();
    assert_eq!(errors.len(), 1);
    assert_eq!((errors[0].code, errors[0].span.file.as_ref(), errors[0].span.line, errors[0].span.col), ("E_FILE_KIND", "p.zorn", 2, 1));
}

#[test]
fn the_whole_program_anchor_is_the_last_member_real_eof() {
    let last = "// é footer 🙂";
    let members = [("a.zorn", "cell c {\n}\n"), ("dir/last.zorn", last)];
    let composed = project(&members);
    assert_at(&composed.span, "dir/last.zorn", last, last.len(), last.len());

    let members = [("a.zorn", "struct A {}\n"), ("b.zorn", "")];
    let composed = project(&members);
    assert_at(&composed.span, "b.zorn", "", 0, 0);

    let tail = "struct T {}\n\n";
    let composed = project(&[("only.zorn", tail)]);
    assert_at(&composed.span, "only.zorn", tail, tail.len(), tail.len());
}

#[test]
fn an_empty_member_list_reports_nothing_and_composes_nothing() {
    let (program, diagnostics) = parse_project(Vec::<(String, Vec<u8>)>::new());
    assert!(program.is_none());
    assert!(diagnostics.is_empty());
}

#[test]
fn invalid_utf8_in_a_member_reaches_the_lexer_unchanged() {
    let members: [(&str, &[u8]); 2] = [("a.zorn", b"struct A {}\n"), ("b.zorn", b"// ok\nstruct B { x: u8 } \xff\n")];
    let (program, diagnostics) = parse_project(members);
    assert!(program.is_none());
    assert_eq!(diagnostics.len(), 1, "{diagnostics:#?}");
    assert_eq!((diagnostics[0].code, diagnostics[0].span.file.as_ref(), diagnostics[0].span.start), ("E_LEX_INVALID_UTF8", "b.zorn", 25));
}

/// The shipped multi-file example renders exactly as its hand-written single-file oracle.
#[test]
fn the_work_queue_example_renders_as_its_single_file_oracle() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../");
    let read = |path: &str| std::fs::read(format!("{root}{path}")).unwrap();
    let members: Vec<_> = ["types.zorn", "queue/operations.zorn", "cell.zorn"].iter()
        .map(|name| (format!("examples/work-queue/{name}"), read(&format!("examples/work-queue/{name}")))).collect();
    let text = fmt_program(&project_bytes(members));
    assert_eq!(text.as_bytes(), read("tests/projects/work_queue/expected.zorn"));
}

fn project_bytes(members: Vec<(String, Vec<u8>)>) -> Program {
    let (program, diagnostics) = parse_project(members);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    program.unwrap()
}
