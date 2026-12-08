//! Differential qualification of verified-work reuse (DESIGN.md §5.6, A90): for every edit the
//! warm verification, which reuses the certificates and `ir.json` of the verified base, must
//! produce exactly the outcome of independent cache-disabled verification.
use std::{fs, path::Path};

use zorn_check::{Certificates, CheckBase, Options, PatchBase, PatchOutcome, Platform, check_program, check_program_reusing,
    verify_patch, verify_patch_with};
use zorn_ir::{FinalIr, ProgramIr, finalize, parse, rebuild};
use zorn_syntax::{FileKind, diag::Severity, parse_program};

/// A live program as a client holds it after fetching and verifying it once.
struct Base {
    ir: ProgramIr,
    fin: FinalIr,
    certificates: Certificates,
}

fn base(source: &str) -> Base {
    let (ast, diagnostics) = parse_program(source, "base.zorn");
    assert!(diagnostics.iter().all(|d| d.severity != Severity::Error), "{diagnostics:?}");
    let (mut ir, lowered) = zorn_ir::lower(ast.unwrap());
    assert!(lowered.is_empty(), "{lowered:?}");
    let diagnostics = check_program(&mut ir, Platform::base(), &Options::default());
    assert!(diagnostics.iter().all(|d| d.severity != Severity::Error), "{diagnostics:?}");
    let fin = finalize(&ir, None).unwrap();
    let fetched = parse(&fin.ir_json).unwrap();
    // What a trusted cache stores is enough to rebuild exactly the fetched program.
    assert!(rebuild(&fin.source, fetched.expression_types.clone()).unwrap() == fetched);
    let mut checked = fetched.clone();
    let (diagnostics, certificates, report) = check_program_reusing(&mut checked, Platform::base(), &Options::default(), None);
    assert!(diagnostics.iter().all(|d| d.severity != Severity::Error), "{diagnostics:?}");
    assert_eq!(report.units_reused, 0);
    Base { ir: fetched, fin, certificates }
}

fn patch_of(base: &Base, template: &str) -> zorn_syntax::Patch {
    let mut text = template.replace("{{ir_hash}}", &base.fin.ir_hash).replace("#BASE#", &format!("#{}", base.fin.ir_hash));
    while let Some(start) = text.find("{{type_hash:") {
        let end = start + text[start..].find("}}").unwrap();
        let name = text[start + 12..end].to_string();
        text.replace_range(start..end + 2, &base.ir.types[&name].type_hash);
    }
    let (ast, diagnostics) = parse_program(&text, "patch.zorn");
    let ast = ast.unwrap_or_else(|| panic!("{diagnostics:?}"));
    let FileKind::Patch(patch) = ast.kind else { panic!("expected a patch") };
    patch
}

struct Verified {
    warm: PatchOutcome,
}

fn verify_with(base: &Base, certificates: Option<&Certificates>, template: &str, grants: &[String]) -> Verified {
    let patch = patch_of(base, template);
    let granted = &base.fin.manifest.caps;
    let cold = verify_patch(&base.ir, granted, grants, &patch, Platform::base(), &Options::default());
    let patch_base = PatchBase { ir: &base.ir, ir_hash: &base.fin.ir_hash, ir_json: &base.fin.ir_json,
        source: &base.fin.source, manifest: &base.fin.manifest, certificates };
    let warm = verify_patch_with(&patch_base, true, granted, grants, &patch, Platform::base(), &Options::default());
    assert_same(&cold, &warm, template);
    Verified { warm }
}

fn verify(base: &Base, template: &str) -> Verified {
    verify_with(base, Some(&base.certificates), template, &[])
}

fn assert_same(cold: &PatchOutcome, warm: &PatchOutcome, label: &str) {
    assert_eq!(cold.diagnostics, warm.diagnostics, "{label}: diagnostics");
    assert_eq!(cold.plan, warm.plan, "{label}: migration plan");
    assert_eq!(cold.migrations, warm.migrations, "{label}: migrations");
    match (&cold.merged, &warm.merged) {
        (None, None) => assert!(warm.certified.is_none(), "{label}: rejected candidates are not certified"),
        (Some(c), Some(w)) => {
            assert!(c.ir_json == w.ir_json, "{label}: ir.json");
            assert_eq!(c.ir_hash, w.ir_hash, "{label}: ir_hash");
            assert_eq!(c.source, w.source, "{label}: source");
            assert_eq!(c.manifest, w.manifest, "{label}: manifest");
            assert_eq!(c.fn_body_hashes, w.fn_body_hashes, "{label}: body hashes");
            assert_eq!(format!("{:?}", c.spans), format!("{:?}", w.spans), "{label}: span map");
            assert!(warm.certified.is_some(), "{label}: verified candidate is certified");
        }
        _ => panic!("{label}: one path accepted the patch"),
    }
    // The elaborated candidate, including destruction schedules, is the same as a cold check.
    if let Some(merged) = &cold.merged {
        let candidate = parse(&merged.ir_json).unwrap();
        let mut fresh = candidate.clone();
        let fresh_diagnostics = check_program(&mut fresh, Platform::base(), &Options::default());
        let certified = &warm.certified.as_ref().unwrap().certificates;
        let mut reused = candidate.clone();
        let (reused_diagnostics, _, _) = check_program_reusing(&mut reused, Platform::base(), &Options::default(),
            Some(&CheckBase { ir: &candidate, certificates: certified }));
        assert_eq!(fresh_diagnostics, reused_diagnostics, "{label}: recheck diagnostics");
        assert!(fresh == reused, "{label}: elaborated candidate differs");
        assert_eq!(warm.certified.as_ref().unwrap().slots, fresh.expression_types, "{label}: certified slots");
    }
}

/// Every patch case of the conformance corpus, verified cold and warm.
#[test]
fn conformance_patches_verify_identically_with_reuse() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/conformance/patch");
    let mut cases: Vec<_> = fs::read_dir(&root).unwrap().map(|e| e.unwrap().path()).collect();
    cases.sort();
    let mut checked = 0;
    let mut reused = 0;
    for case in cases {
        let Ok(base_source) = fs::read_to_string(case.join("base.zorn")) else { continue };
        let Ok(patch) = fs::read_to_string(case.join("patch.zorn")) else { continue };
        let expect: serde_json::Value = serde_json::from_str(&fs::read_to_string(case.join("expect.json")).unwrap()).unwrap();
        let grants: Vec<String> = expect["request"]["grant"].as_array().into_iter().flatten()
            .map(|g| g.as_str().unwrap().to_string()).collect();
        let base = base(&base_source);
        let Verified { warm, .. } = verify_with(&base, Some(&base.certificates), &patch, &grants);
        // The same edit with no certificates (an empty cache) is also identical.
        verify_with(&base, None, &patch, &grants);
        checked += warm.reuse.check.units_checked;
        reused += warm.reuse.check.units_reused;
    }
    assert!(reused > 0 && checked > 0, "the corpus exercises both reuse and rechecking ({reused} reused, {checked} checked)");
}

/// A cell with a helper called by 33 functions (32 of them unused), owned values whose
/// destruction is scheduled, an inferred array type, an invariant and a warning.
fn fanout_source() -> String {
    let mut s = String::from("enum Mode { Idle, Ready(u64) }
struct State { value: u64, mode: Mode, events: u64 }
cell app { state: State; caps: []; invariant: state.events >= 0u64; }
fn app.init() -> State { return State { value: 1u64, mode: Mode::Idle, events: 0u64 }; }
fn app.step(inout s: State, _dt: f64) -> void {
    s.value = caller_0(s.value);
    s.events = wrapping_add(s.events, cast<u64>(owned(true)));
    match s.mode {
        Mode::Idle => { s.mode = Mode::Ready(s.value); }
        Mode::Ready(n) => { s.value = wrapping_add(s.value, n); }
    }
}
/// Adds one.
fn rule(x: u64) -> u64 { return wrapping_add(x, 1u64); }
fn owned(flag: bool) -> usize {
    let a: Arena<i64> = arena_new();
    let picks = [1u32, 2u32, 3u32];
    if flag {
        let b: Arena<i64> = arena_new();
        return arena_len(in b) + cast<usize>(picks[0]);
    } else {
        let b: Arena<i64> = arena_new();
        assert arena_len(in b) == 0usize;
    }
    while flag {
        let c: Arena<i64> = arena_new();
        if arena_len(in c) == 0usize { break; }
    }
    return arena_len(in a);
}
fn noisy(x: u64) -> u64 {
    let unused = 3u64;
    return x;
}
");
    for i in 0..33 {
        s.push_str(&format!("fn caller_{i}(x: u64) -> u64 {{ return rule(wrapping_mul(x, {}u64)); }}\n", i + 2));
    }
    s
}

#[test]
fn local_body_edit_rechecks_only_the_edited_body() {
    let base = base(&fanout_source());
    let Verified { warm, .. } = verify(&base, "patch app base #BASE# {
    fn rule(x: u64) -> u64 { return wrapping_add(x, 2u64); }
}");
    let check = warm.reuse.check;
    assert!(check.declarations_unchanged);
    assert_eq!((check.units_checked, check.units_reused), (2, check.units - 2), "{check:?}");
    // The edited body and the noisy function (whose warning is reported again at its current
    // location) are checked; every other unit, including the invariant, is reused.
    let fin = warm.reuse.finalize;
    assert_eq!(fin.items_reused, fin.items - 2, "{fin:?}");
    assert_eq!(fin.bodies_reused, fin.bodies - 1, "{fin:?}");
    assert!(warm.diagnostics.iter().any(|d| d.code == "W_UNUSED_VARIABLE"));
}

#[test]
fn signature_edit_revalidates_every_dependent() {
    let base = base(&fanout_source());
    // Renaming a parameter keeps the signature hash but changes the declarations.
    let Verified { warm, .. } = verify(&base, "patch app base #BASE# {
    fn rule(y: u64) -> u64 { return wrapping_add(y, 1u64); }
}");
    let check = warm.reuse.check;
    assert!(!check.declarations_unchanged);
    assert_eq!(check.units_checked, check.units, "{check:?}");
    // A changed result type rejects all 33 inherited callers, used or not.
    let Verified { warm, .. } = verify(&base, "patch app base #BASE# {
    fn rule(x: u64) -> i64 { return 1i64; }
}");
    let inherited = warm.diagnostics.iter().filter(|d| d.details["inherited"] == true && d.severity == Severity::Error).count();
    assert_eq!(inherited, 33, "{:?}", warm.diagnostics);
    assert!(warm.merged.is_none() && warm.certified.is_none());
}

#[test]
fn layout_caps_invariant_and_migration_edits_match_cold_verification() {
    let base = base(&fanout_source());
    let state = "patch app base #BASE# {
    struct State { value: u64, mode: Mode, events: u64, extra: u32 }
    fn app.init() -> State { return State { value: 1u64, mode: Mode::Idle, events: 0u64, extra: 0u32 }; }
    migrate State#{{type_hash:State}} -> State (old) { return State { extra: 7u32, ..old }; }
}";
    let Verified { warm, .. } = verify(&base, state);
    assert!(warm.merged.is_some() && warm.plan.is_some(), "{:?}", warm.diagnostics);
    assert!(!warm.reuse.check.declarations_unchanged);
    // A field type change breaks an inherited use of the field.
    verify(&base, "patch app base #BASE# {
    struct State { value: u32, mode: Mode, events: u64 }
    migrate State#{{type_hash:State}} -> State (old) { return State { value: 0u32, mode: old.mode, events: old.events }; }
}");
    // Requested capabilities beyond the grants are refused at the same gate either way.
    let caps = "patch app base #BASE# {
    caps: [log];
}";
    let Verified { warm, .. } = verify(&base, caps);
    assert!(warm.diagnostics.iter().any(|d| d.code == "E_PATCH_CAP_ESCALATION"));
    let Verified { warm, .. } = verify_with(&base, Some(&base.certificates), caps, &["log".to_string()]);
    assert!(warm.merged.is_some(), "{:?}", warm.diagnostics);
    // Invariant replacement and an ill-typed invariant.
    verify(&base, "patch app base #BASE# {
    invariant: state.value > 0u64;
}");
    let Verified { warm, .. } = verify(&base, "patch app base #BASE# {
    invariant: state.value;
}");
    assert!(warm.merged.is_none());
    // A same-schema repair with an unchanged program still verifies its migration.
    let Verified { warm, .. } = verify(&base, "patch app base #BASE# {
    migrate State#{{type_hash:State}} -> State (old) { return State { value: 9u64, ..old }; }
}");
    assert!(warm.plan.is_some() && warm.reuse.check.declarations_unchanged, "{:?}", warm.diagnostics);
    assert_eq!(warm.merged.unwrap().ir_hash, base.fin.ir_hash);
}

#[test]
fn moved_definitions_report_current_locations() {
    let base = base(&fanout_source());
    // Re-submitting the warning's function unchanged but at another position in the patch
    // file: the warning and its location come from the patch, not from the base.
    let Verified { warm, .. } = verify(&base, "patch app base #BASE# {


    fn noisy(x: u64) -> u64 {
        let unused = 3u64;
        return x;
    }
    fn rule(x: u64) -> u64 { return wrapping_add(x, 5u64); }
}");
    let warning = warm.diagnostics.iter().find(|d| d.code == "W_UNUSED_VARIABLE").unwrap();
    assert_eq!(warning.span.file.as_ref(), "patch.zorn");
    assert_eq!(warning.span.line, 5);
    // An unchanged function at another position reuses its certificate; its destruction
    // schedule is projected onto the patch's locations (compared in `assert_same`).
    let Verified { warm, .. } = verify(&base, "patch app base #BASE# {
    fn rule(x: u64) -> u64 { return wrapping_add(x, 5u64); }
    fn owned(flag: bool) -> usize {
        let a: Arena<i64> = arena_new();
        let picks = [1u32, 2u32, 3u32];
        if flag {
            let b: Arena<i64> = arena_new();
            return arena_len(in b) + cast<usize>(picks[0]);
        } else {
            let b: Arena<i64> = arena_new();
            assert arena_len(in b) == 0usize;
        }
        while flag {
            let c: Arena<i64> = arena_new();
            if arena_len(in c) == 0usize { break; }
        }
        return arena_len(in a);
    }
}");
    // Checked: the edited rule and noisy (it has a warning). `owned` is reused.
    assert_eq!(warm.reuse.check.units_checked, 2, "{:?}", warm.reuse.check);
}

#[test]
fn stale_base_is_rejected_with_a_warm_cache() {
    let base = base(&fanout_source());
    let Verified { warm, .. } = verify(&base, "patch app base #00000000 {
    fn rule(x: u64) -> u64 { return wrapping_add(x, 2u64); }
}");
    let stale = &warm.diagnostics[0];
    assert_eq!(stale.code, "E_PATCH_STALE_BASE");
    assert_eq!(stale.fixes[0].replacement, format!("#{}", base.fin.ir_hash));
    assert!(warm.merged.is_none());
}

#[test]
fn change_back_keeps_distinct_lineage() {
    let original = base(&fanout_source());
    let Verified { warm, .. } = verify(&original, "patch app base #BASE# {
    fn rule(x: u64) -> u64 { return wrapping_add(x, 2u64); }
}");
    // The edited program becomes the live base; its certificates come from the warm job.
    let merged = warm.merged.unwrap();
    let certified = warm.certified.unwrap();
    let ir = rebuild(&merged.source, certified.slots.clone()).unwrap();
    assert!(ir == parse(&merged.ir_json).unwrap());
    let edited = Base { ir, fin: merged, certificates: certified.certificates };
    let Verified { warm, .. } = verify(&edited, "patch app base #BASE# {
    /// Adds one.
    fn rule(x: u64) -> u64 { return wrapping_add(x, 1u64); }
}");
    let back = warm.merged.unwrap();
    assert_eq!(back.ir_hash, original.fin.ir_hash, "the program is the original again");
    assert_eq!(back.manifest.base_ir_hash.as_deref(), Some(edited.fin.ir_hash.as_str()), "with the edited parent");
    assert_eq!(warm.reuse.check.units_checked, 2);
}

#[test]
fn unusable_certificates_fall_back_to_fresh_checks() {
    let base = base(&fanout_source());
    let edit = "patch app base #BASE# {
    fn rule(x: u64) -> u64 { return wrapping_add(x, 2u64); }
}";
    let mut foreign = base.certificates.clone();
    foreign.toolchain = "another toolchain".into();
    let Verified { warm, .. } = verify_with(&base, Some(&foreign), edit, &[]);
    assert_eq!(warm.reuse.check.units_reused, 0);
    let mut quiet = base.certificates.clone();
    quiet.warnings = false;
    let Verified { warm, .. } = verify_with(&base, Some(&quiet), edit, &[]);
    assert_eq!(warm.reuse.check.units_reused, 0);
    let mut truncated = base.certificates.clone();
    for c in &mut truncated.units { c.slots.pop(); }
    let Verified { warm, .. } = verify_with(&base, Some(&truncated), edit, &[]);
    assert_eq!(warm.reuse.check.units_reused, 0);
    let mut misplaced = base.certificates.clone();
    for c in &mut misplaced.units { for (i, _) in &mut c.block_exits { *i += 1000; } }
    verify_with(&base, Some(&misplaced), edit, &[]);
    let mut uninternable = base.certificates.clone();
    for c in &mut uninternable.units { c.interned.push("Arena<Missing>".into()); }
    let Verified { warm, .. } = verify_with(&base, Some(&uninternable), edit, &[]);
    assert_eq!(warm.reuse.check.units_reused, 0);
}
