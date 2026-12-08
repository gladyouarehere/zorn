use std::{fs, path::Path};

use zorn_check::{Options, PatchOutcome, Platform, check_program, verify_patch,
    diff::{DerivedPatch, check_exact, derive_patch}};
use zorn_ir::{FinalIr, MigrationKind, ProgramIr, finalize, lower};
use zorn_syntax::{CellMemberKind, Diagnostic, FileKind, ItemKind, Node, Patch, PatchItemKind, QName,
    Removal, fmt_program, parse_program};

const BASE: &str = r#"
struct State { n: u64, salt: u64 }
cell c { state: State; caps: []; }
fn c.init() -> State { return State { n: 0, salt: 0 }; }
fn delta(n: u64) -> u64 { return n + 1; }
fn c.step(inout s: State, dt: f64) -> void { s.n += delta(1); }
"#;
const OPTIONS: Options = Options { warnings: false };

fn check(source: &str, file: &str) -> Result<ProgramIr, Vec<Diagnostic>> {
    let (ast, diagnostics) = parse_program(source, file);
    if !diagnostics.is_empty() { return Err(diagnostics); }
    let (mut ir, diagnostics) = lower(ast.unwrap());
    if !diagnostics.is_empty() { return Err(diagnostics); }
    let diagnostics = check_program(&mut ir, Platform::base(), &OPTIONS);
    if !diagnostics.is_empty() { return Err(diagnostics); }
    Ok(ir)
}

fn program(source: &str) -> ProgramIr { check(source, "program.zorn").unwrap() }

fn patch(source: &str) -> Patch {
    let (ast, diagnostics) = parse_program(source, "patch.zorn");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let FileKind::Patch(patch) = ast.unwrap().kind else { panic!("expected a patch") };
    patch
}

fn exact(outcome: PatchOutcome, edited: &ProgramIr, reordered: bool) -> FinalIr {
    let merged = outcome.merged.unwrap_or_else(|| panic!("{:?}", outcome.diagnostics));
    let target = finalize(edited, None).unwrap();
    assert_eq!(check_exact(&merged, edited), Ok(reordered));
    assert_eq!(merged.ir_hash != target.ir_hash, reordered);
    if !reordered { assert_eq!(merged.ir_json, target.ir_json); }
    merged
}

fn edit(base: &str, target: &str, reordered: bool) -> (DerivedPatch, FinalIr) {
    let (live, edited) = (program(base), program(target));
    let anchor = finalize(&live, None).unwrap();
    let live = zorn_ir::parse(&anchor.ir_json).unwrap();
    let derived = derive_patch(&live, &edited, &[]).unwrap();
    assert_eq!(derived.patch.kind.base, anchor.ir_hash);
    let caps = finalize(&edited, None).unwrap().manifest.caps;
    let outcome = verify_patch(&live, &anchor.manifest.caps, &caps, &derived.patch, Platform::base(), &OPTIONS);
    let merged = exact(outcome, &edited, reordered);
    (derived, merged)
}

#[test]
fn body_only_change() {
    let (derived, _) = edit(BASE, &BASE.replace("n + 1", "n + 2"), false);
    assert_eq!(derived.changed, ["delta"]);
    assert!(derived.added.is_empty() && derived.removed.is_empty());
}

#[test]
fn signature_change_and_updated_caller() {
    let edited = BASE.replace("delta(n: u64)", "delta(n: u64, m: u64)")
        .replace("n + 1", "n + m").replace("delta(1)", "delta(1, 2)");
    let (derived, _) = edit(BASE, &edited, false);
    assert_eq!(derived.changed, ["delta", "c.step"]);
}

#[test]
fn append_and_remove_functions() {
    let base = format!("{BASE}\nfn unused() -> u64 {{ return 5; }}\n");
    let edited = format!("{BASE}\nfn new_helper() -> u64 {{ return 9; }}\n");
    let (derived, _) = edit(&base, &edited, false);
    assert_eq!(derived.added, ["new_helper"]);
    assert_eq!(derived.removed, ["unused"]);
    assert!(derived.changed.is_empty());
}

#[test]
fn add_detached_field_alongside_derivable_state_change() {
    let base = format!("{BASE}\nstruct Detached {{ n: u64 }}\n");
    let edited = base.replace("n: u64, salt: u64", "salt: u64, n: u64")
        .replace("Detached { n: u64 }", "Detached { n: u64, extra: u64 }");
    let (derived, merged) = edit(&base, &edited, false);
    assert_eq!(derived.changed, ["State", "c.init", "c.step", "Detached"]);
    assert!(merged.manifest.migration.unwrap().plan.iter().any(|step| step.kind == MigrationKind::DerivedStruct));
}

#[test]
fn added_live_field_needs_explicit_migration() {
    let live = program(BASE);
    let edited = program(&BASE.replace("salt: u64", "salt: u64, extra: u64").replace("salt: 0", "salt: 0, extra: 7"));
    let derived = derive_patch(&live, &edited, &[]).unwrap();
    let verify = |patch| verify_patch(&live, &[], &[], patch, Platform::base(), &OPTIONS);
    let rejected = verify(&derived.patch);
    assert_eq!(rejected.diagnostics.iter().map(|d| d.code).collect::<Vec<_>>(), ["E_PATCH_MISSING_MIGRATE"]);
    assert!(rejected.merged.is_none());

    let supplied = patch(&format!("patch c base #{} {{ migrate State#{} -> State (old) {{ return State {{ extra: 7, ..old }}; }} }}",
        derived.patch.kind.base, live.types["State"].type_hash));
    let derived = derive_patch(&live, &edited, &supplied.kind.items).unwrap();
    let merged = exact(verify(&derived.patch), &edited, false);
    assert_eq!(merged.manifest.migration.unwrap().plan.last().unwrap().kind, MigrationKind::User);
}

#[test]
fn append_enum_variant() {
    let base = format!("enum Mode {{ Idle }}\n{}", BASE.replace("salt: u64", "mode: Mode").replace("salt: 0", "mode: Mode::Idle"));
    let (derived, merged) = edit(&base, &base.replace("enum Mode { Idle }", "enum Mode { Idle, Running }"), false);
    assert!(derived.changed.iter().any(|name| name == "Mode"));
    assert!(merged.manifest.migration.unwrap().plan.iter().any(|step| step.kind == MigrationKind::DerivedEnum));
}

#[test]
fn add_change_and_remove_invariants_without_touching_other_members() {
    let first = BASE.replace("caps: [];", "caps: []; invariant: state.n >= state.salt;");
    let second = first.replace("state.n >= state.salt;", "state.n >= state.salt; invariant: state.n != 7;");
    let changed = second.replace("state.n != 7", "state.n != 8");
    for (before, after, count) in [(BASE, first.as_str(), 1), (&first, &second, 2), (&second, &changed, 2), (&changed, &first, 1)] {
        let (derived, _) = edit(before, after, false);
        assert_eq!(derived.patch.kind.items.len(), count);
        assert!(derived.patch.kind.items.iter().all(|i| matches!(i.kind, PatchItemKind::Member(CellMemberKind::Invariant(_)))));
    }
    let (derived, merged) = edit(&first, BASE, false);
    assert!(matches!(derived.patch.kind.items.as_slice(), [item] if item.kind == PatchItemKind::Remove(Removal::Invariants)));
    assert!(merged.manifest.invariants.is_empty());
}

#[test]
fn change_capability_ceiling() {
    let (derived, merged) = edit(BASE, &BASE.replace("caps: []", "caps: [log]"), false);
    assert!(matches!(derived.patch.kind.items.as_slice(), [item] if matches!(item.kind, PatchItemKind::Member(CellMemberKind::Caps(_)))));
    assert_eq!(merged.manifest.caps, ["log"]);
}

#[test]
fn comment_only_patch_survives_emitting_and_parsing() {
    let live = program(BASE);
    let original = finalize(&live, None).unwrap();
    let edited = program(&BASE.replace("fn delta", "/// Compute a delta.\nfn delta")
        .replace("return n + 1; }", "return n + 1; // Keep a minimum of one.\n}"));
    let derived = derive_patch(&live, &edited, &[]).unwrap();
    assert_eq!(derived.changed, ["delta"]);
    let emitted = fmt_program(&Node { kind: FileKind::Patch(derived.patch), span: edited.ast.span.clone(),
        focus: None, cap_locations: None, parts: None, trivia: Default::default() });
    let outcome = verify_patch(&live, &[], &[], &patch(&emitted), Platform::base(), &OPTIONS);
    let merged = exact(outcome, &edited, false);
    assert_eq!(merged.fn_body_hashes, original.fn_body_hashes);
    assert_ne!(merged.ir_hash, original.ir_hash);
}

#[test]
fn reordered_definitions_and_new_members_report_the_merge_order() {
    let edited = format!("fn earlier() -> u64 {{ return 3; }}\n{}", BASE.replace("state: State; caps: [];", "caps: []; invariant: state.n >= 0; state: State;"));
    let (_, merged) = edit(BASE, &edited, true);
    assert!(merged.source.starts_with("struct State"));
    assert!(merged.source.ends_with("fn earlier() -> u64 {\n    return 3;\n}\n"));
}

#[test]
fn identical_and_order_only_edits_require_a_migration() {
    let live = program(BASE);
    let (rest, last) = BASE.trim_end().rsplit_once('\n').unwrap();
    let reordered = format!("{last}\n{rest}");
    let reordered = program(&reordered.replace("state: State; caps: [];", "caps: []; state: State;"));
    let anchor = finalize(&live, None).unwrap();
    let supplied = patch(&format!("patch c base #{} {{ migrate State#{} -> State (old) {{ return State {{ n: old.n + 1, ..old }}; }} }}",
        anchor.ir_hash, live.types["State"].type_hash));
    for (edited, order_only) in [(&live, false), (&reordered, true)] {
        assert_eq!(derive_patch(&live, edited, &[]).unwrap_err()[0].code, "E_PATCH_NOOP");
        let derived = derive_patch(&live, edited, &supplied.kind.items).unwrap();
        let outcome = verify_patch(&live, &[], &[], &derived.patch, Platform::base(), &OPTIONS);
        let merged = exact(outcome, edited, order_only);
        assert_eq!(merged.ir_hash, anchor.ir_hash);
        assert_eq!(merged.manifest.migration.unwrap().plan.last().unwrap().kind, MigrationKind::User);
    }
}

#[test]
fn reject_wrong_cell_and_unrepresentable_comments_or_caps() {
    let live = program(BASE);
    let renamed = program(&BASE.replace("cell c", "cell d").replace("fn c.", "fn d."));
    assert_eq!(derive_patch(&live, &renamed, &[]).unwrap_err()[0].code, "E_PATCH_CELL_MISMATCH");
    for (source, edit) in [(format!("{BASE}\n// File footer\n"), "file_footer"),
        (BASE.replace("cell c", "/// Cell doc\ncell c"), "cell_comments"),
        (BASE.replace("caps: [];", ""), "caps_members"),
        (BASE.replace("caps: [];", "caps: []; caps: [log];"), "caps_members")]
    {
        let edited = check(&source, "edited.zorn").unwrap();
        let diagnostics = derive_patch(&live, &edited, &[]).unwrap_err();
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code, "E_APPLY_UNREPRESENTABLE");
        assert_eq!(diagnostics[0].details["edit"], edit);
        assert_eq!(diagnostics[0].span.file.as_ref(), "edited.zorn");
    }
}

#[test]
fn exactness_does_not_ignore_relative_invariant_order_or_trivia() {
    let base = BASE.replace("caps: [];", "caps: []; invariant: state.n != 2; invariant: state.n != 3;");
    let original = finalize(&program(&base), None).unwrap();
    let wrong = program(&base.replace("state.n != 2; invariant: state.n != 3", "state.n != 3; invariant: state.n != 2"));
    assert!(check_exact(&original, &wrong).is_err());
    let wrong = program(&base.replace("fn delta", "// Trivia was lost\nfn delta"));
    assert!(check_exact(&original, &wrong).is_err());
}

fn choose(seed: &mut u64, n: usize) -> usize {
    *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
    ((*seed >> 32) as usize) % n
}

fn rename(item: &mut ItemKind, name: String, member: Option<String>) -> bool {
    match item {
        ItemKind::Struct(decl) => decl.name = name,
        ItemKind::Enum(decl) => decl.name = name,
        ItemKind::Function(fun) => fun.signature.name = QName { name, member },
        _ => return false,
    }
    true
}

#[test]
fn seeded_check_pass_edits_are_exact_up_to_order() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/conformance/check/pass");
    let mut paths: Vec<_> = fs::read_dir(root).unwrap().map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "zorn")).collect();
    paths.sort();
    // A run-once program (DESIGN.md §10.6.1) has no running cell, so it is never a patch base.
    paths.retain(|path| {
        let source = fs::read_to_string(path).unwrap();
        !zorn_ir::is_run_once(&check(&source, path.to_str().unwrap()).unwrap().ast)
    });
    let corpus: Vec<_> = paths.iter().map(|path| {
        let ir = check(&fs::read_to_string(path).unwrap(), path.to_str().unwrap()).unwrap();
        let final_ir = finalize(&ir, None).unwrap();
        (ir, final_ir)
    }).collect();

    let mut seed = 0x7f21_d059_ba31_6479;
    let mut by_operation = [0; 3];
    for attempt in 0..5000 {
        let origin = choose(&mut seed, corpus.len());
        let (live, base) = &corpus[origin];
        let mut ast = live.ast.clone();
        let FileKind::Program(items) = &mut ast.kind else { unreachable!() };
        let i = choose(&mut seed, items.len());
        if matches!(items[i].kind, ItemKind::Cell { .. }) { continue; }
        let op = choose(&mut seed, by_operation.len());
        let mut reordered = false;
        match op {
            0 => { items.remove(i); }
            1 => {
                let mut copy = items[i].clone();
                if !rename(&mut copy.kind, format!("diff_new_{attempt}"), None) { continue; }
                let position = choose(&mut seed, items.len() + 1);
                reordered = position != items.len();
                items.insert(position, copy);
            }
            _ => {
                let donor = (origin + 1 + choose(&mut seed, corpus.len() - 1)) % corpus.len();
                let FileKind::Program(donors) = &corpus[donor].0.ast.kind else { unreachable!() };
                let mut donor = donors[choose(&mut seed, donors.len())].clone();
                let (name, member) = match (&items[i].kind, &donor.kind) {
                    (ItemKind::Function(f), ItemKind::Function(_)) => (f.signature.name.name.clone(), f.signature.name.member.clone()),
                    (ItemKind::Struct(s), ItemKind::Struct(_)) => (s.name.clone(), None),
                    (ItemKind::Enum(e), ItemKind::Enum(_)) => (e.name.clone(), None),
                    _ => continue,
                };
                assert!(rename(&mut donor.kind, name, member));
                if items[i] == donor { continue; }
                items[i] = donor;
            }
        }
        let Ok(edited) = check(&fmt_program(&ast), "mutant.zorn") else { continue };
        // Layout changes requiring a separately authored migration are exercised above.
        if edited.types[&base.manifest.state_type].type_hash != base.manifest.state_type_hash { continue; }
        let derived = derive_patch(live, &edited, &[]).unwrap_or_else(|ds| panic!("{} attempt {attempt}: {ds:?}", paths[origin].display()));
        let outcome = verify_patch(live, &base.manifest.caps, &[], &derived.patch, Platform::base(), &OPTIONS);
        exact(outcome, &edited, reordered);
        by_operation[op] += 1;
        if by_operation.iter().sum::<usize>() == 200 { break; }
    }
    assert_eq!(by_operation.iter().sum::<usize>(), 200);
    assert!(by_operation.into_iter().all(|count| count > 0), "edits by operation: {by_operation:?}");
}
