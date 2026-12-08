use std::{fs, path::Path};

use zorn_check::{CheckedMigrate, MigrationPlan, Options, PatchOutcome, Platform, check_program, verify_patch};
use zorn_ir::{FinalIr, MigrationKind, ProgramIr, emit, finalize, lower, parse, visit_block_exprs};
use zorn_syntax::{Diagnostic, FileKind, PatchItemKind, Span, diag::Severity, parse_program};
use serde::Deserialize;
use serde_json::json;

struct Live {
    ir: ProgramIr,
    base: FinalIr,
}

impl Live {
    fn new(source: &str, file: &str) -> Self {
        let (ast, diagnostics) = parse_program(source, file);
        assert!(diagnostics.is_empty(), "{file}: {diagnostics:?}");
        let (mut ir, diagnostics) = lower(ast.unwrap());
        assert!(diagnostics.is_empty(), "{file}: {diagnostics:?}");
        let diagnostics = check_program(&mut ir, Platform::base(), &Options::default());
        assert!(errors(&diagnostics).is_empty(), "{file}: {diagnostics:?}");
        let base = finalize(&ir, None).unwrap();
        let ir = parse(&base.ir_json).unwrap();
        Self { ir, base }
    }

    fn template(&self, source: &str) -> String {
        let mut source = source.replace("{{ir_hash}}", &self.base.ir_hash);
        while let Some((_, rest)) = source.split_once("{{type_hash:") {
            let (name, _) = rest.split_once("}}").expect("unclosed type hash template");
            source = source.replace(&format!("{{{{type_hash:{name}}}}}"), &self.ir.types[name].type_hash);
        }
        source
    }

    fn verify(&self, source: &str, file: &str, extra: &[String]) -> PatchOutcome {
        self.verify_with_grants(source, file, &self.base.manifest.caps, extra, &Options::default())
    }

    fn verify_with_grants(&self, source: &str, file: &str, granted: &[String], extra: &[String], options: &Options) -> PatchOutcome {
        let (patch, diagnostics) = parse_program(source, file);
        assert!(diagnostics.is_empty(), "{file}: {diagnostics:?}");
        let FileKind::Patch(patch) = patch.unwrap().kind else { panic!("{file}: expected a patch") };
        let outcome = verify_patch(&self.ir, granted, extra, &patch, Platform::base(), options);
        assert_eq!(emit(&self.ir).unwrap(), self.base.ir_json, "{file}: live IR changed");
        outcome
    }
}

struct Case {
    live: Live,
    source: String,
    file: String,
}

impl Case {
    fn load(name: &str) -> Self {
        Self::from_dir(&corpus_dir().join(name))
    }

    fn from_dir(dir: &Path) -> Self {
        let base = dir.join("base.zorn");
        let live = Live::new(&fs::read_to_string(&base).unwrap(), base.to_str().unwrap());
        let patch = dir.join("patch.zorn");
        let source = live.template(&fs::read_to_string(&patch).unwrap());
        Self { live, source, file: patch.into_os_string().into_string().unwrap() }
    }

    fn verify(&self) -> PatchOutcome {
        self.live.verify(&self.source, &self.file, &[])
    }
}

fn corpus_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/conformance/patch")
}

fn errors(diagnostics: &[Diagnostic]) -> Vec<&str> {
    diagnostics.iter().filter(|d| d.severity == Severity::Error).map(|d| d.code).collect()
}

fn merged(outcome: &PatchOutcome) -> &FinalIr {
    assert!(errors(&outcome.diagnostics).is_empty(), "{:?}", outcome.diagnostics);
    let merged = outcome.merged.as_ref().expect("verification did not produce merged IR");
    assert_eq!(merged.manifest.migration, outcome.plan);
    merged
}

fn rejected<'a>(outcome: &'a PatchOutcome, code: &str) -> &'a Diagnostic {
    assert_eq!(errors(&outcome.diagnostics), [code], "{:?}", outcome.diagnostics);
    assert!(outcome.merged.is_none() && outcome.plan.is_none() && outcome.migrations.is_empty());
    outcome.diagnostics.iter().find(|d| d.code == code).unwrap()
}

#[derive(Deserialize)]
struct Oracle {
    verify: Verify,
    #[serde(default)]
    request: Request,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Verify { Ok(String), Errors(Vec<String>) }

#[derive(Default, Deserialize)]
struct Request {
    #[serde(default)]
    grant: Vec<String>,
}

#[test]
fn patch_corpus_verification() {
    let mut dirs: Vec<_> = fs::read_dir(corpus_dir()).unwrap().map(|dir| dir.unwrap().path()).filter(|path| path.is_dir()).collect();
    dirs.sort();
    assert!(!dirs.is_empty(), "empty patch corpus");
    for dir in dirs {
        let case = Case::from_dir(&dir);
        let oracle: Oracle = serde_json::from_slice(&fs::read(dir.join("expect.json")).unwrap()).unwrap();
        let outcome = case.live.verify(&case.source, &case.file, &oracle.request.grant);
        match oracle.verify {
            Verify::Ok(ok) => {
                assert_eq!(ok, "ok", "{}", dir.display());
                assert!(errors(&outcome.diagnostics).is_empty(), "{}: {:?}", dir.display(), outcome.diagnostics);
                assert_eq!(merged(&outcome).manifest.base_ir_hash.as_deref(), Some(case.live.base.ir_hash.as_str()));
            }
            Verify::Errors(expected) => {
                assert_eq!(errors(&outcome.diagnostics), expected, "{}: {:?}", dir.display(), outcome.diagnostics);
                assert!(outcome.merged.is_none() && outcome.plan.is_none() && outcome.migrations.is_empty(), "{}", dir.display());
            }
        }
    }
}

fn apply_hash_fix(case: &Case, diagnostic: &Diagnostic, found: &str, expected: &str) -> String {
    let [fix] = diagnostic.fixes.as_slice() else { panic!("expected one hash fix: {diagnostic:?}") };
    assert_eq!(fix.span.file.as_ref(), case.file.as_str());
    assert_eq!(slice(&case.source, &fix.span), format!("#{found}"));
    assert_eq!(fix.replacement, format!("#{expected}"));
    let mut fixed = case.source.clone();
    fixed.replace_range(fix.span.start..fix.span.end, &fix.replacement);
    fixed
}

fn slice<'a>(source: &'a str, span: &Span) -> &'a str {
    &source[span.start..span.end]
}

#[test]
fn anchors_are_checked_and_hash_fixes_replace_only_the_bad_token() {
    let case = Case::load("wrong_cell");
    assert_eq!(rejected(&case.verify(), "E_PATCH_CELL_MISMATCH").details, json!({"expected":"counter", "actual":"another"}));

    let case = Case::load("wrong_same_schema_migrate_hash");
    let outcome = case.verify();
    let diagnostic = rejected(&outcome, "E_PATCH_HASH_MISMATCH");
    let (found, expected) = (&case.live.ir.types["Detached"].type_hash, &case.live.ir.types["CounterState"].type_hash);
    assert_eq!(diagnostic.details, json!({"type":"CounterState", "expected":expected, "actual":found}));
    let fixed = apply_hash_fix(&case, diagnostic, found, expected);
    let fixed = case.live.verify(&fixed, &case.file, &[]);
    assert_eq!(merged(&fixed).ir_hash, case.live.base.ir_hash);
    assert_eq!(fixed.plan.unwrap().plan[0].kind, MigrationKind::User);
}

#[test]
fn stale_base_hash_fix_requires_review_of_the_live_source() {
    let case = Case::load("code_only");
    merged(&case.verify());
    let intervening = case.source.replace("s.count += 10;", "assert s.count >= 0; s.count += 1;");
    let outcome = case.live.verify(&intervening, &case.file, &[]);
    let current = merged(&outcome);
    assert_eq!(current.manifest.state_type_hash, case.live.base.manifest.state_type_hash);
    let live = Live::new(&current.source, "live.zorn");

    let outcome = live.verify(&case.source, &case.file, &[]);
    let diagnostic = rejected(&outcome, "E_PATCH_STALE_BASE");
    assert_eq!(diagnostic.details, json!({"expected":current.ir_hash, "actual":case.live.base.ir_hash}));
    let [fix] = diagnostic.fixes.as_slice() else { panic!("{diagnostic:?}") };
    assert_eq!(fix.span.file.as_ref(), case.file.as_str());
    assert_eq!(slice(&case.source, &fix.span), format!("#{}", case.live.base.ir_hash));
    assert_eq!(fix.replacement, format!("#{}", current.ir_hash));
    assert!(fix.description.to_ascii_lowercase().contains("re-read"));

    // Rebase the intended edit onto the reviewed function, not just onto its hash.
    let function = live.base.source.split_once("fn counter.step").unwrap().1.trim_end();
    assert!(function.contains("assert s.count >= 0;"));
    let reviewed = format!("patch counter base #{} {{\nfn counter.step{}\n}}",
        live.base.ir_hash, function.replace("s.count += 1;", "s.count += 10;"));
    let outcome = live.verify(&reviewed, &case.file, &[]);
    let candidate = merged(&outcome);
    assert_eq!(candidate.manifest.base_ir_hash.as_deref(), Some(current.ir_hash.as_str()));
    assert!(candidate.source.contains("assert s.count >= 0;"));
    assert!(candidate.source.contains("s.count += 10;"));
}

#[test]
fn hash_fixes_inside_a_migration_address_only_the_token() {
    let case = Case::load("enum_removed_variant");
    let hash = &case.live.ir.types["Mode"].type_hash;
    let mut patch = case.source.replace("match old {",
        "let before: Mode\n #deadbeef = Mode\n #deadbeef ::Idle;\n match old {")
        .replace(&format!("Mode#{hash}::Ready =>"), "Mode\n #deadbeef ::Ready =>");
    let outcome = case.live.verify(&patch, &case.file, &[]);
    let errors: Vec<_> = outcome.diagnostics.iter().filter(|d| d.severity == Severity::Error).collect();
    assert_eq!(errors.len(), 3, "{errors:?}");
    for diagnostic in errors.into_iter().rev() {
        assert_eq!(diagnostic.code, "E_PATCH_HASH_MISMATCH");
        let [fix] = diagnostic.fixes.as_slice() else { panic!("{diagnostic:?}") };
        assert_eq!(slice(&patch, &fix.span), "#deadbeef");
        assert_eq!(fix.replacement, format!("#{hash}"));
        patch.replace_range(fix.span.start..fix.span.end, &fix.replacement);
    }
    merged(&case.live.verify(&patch, &case.file, &[]));
}

#[test]
fn replacements_keep_position_and_append_in_patch_order() {
    let case = Case::load("remove_unused");
    let patch = case.live.template(r#"patch counter base #{{ir_hash}} {
        fn z() -> i64 { return 7; }
        remove fn increment;
        fn counter.step(inout s: CounterState, dt: f64) -> void { s.count += z(); }
        fn a() -> i64 { return 8; }
    }"#);
    let outcome = case.live.verify(&patch, &case.file, &[]);
    let new = merged(&outcome);
    assert!(!new.manifest.functions.contains_key("increment"));
    assert_ne!(new.fn_body_hashes["counter.step"], case.live.base.fn_body_hashes["counter.step"]);
    assert_eq!(new.fn_body_hashes["counter.init"], case.live.base.fn_body_hashes["counter.init"]);
    let source = &new.source;
    assert!(source.find("fn counter.init").unwrap() < source.find("fn counter.step").unwrap());
    assert!(source.find("fn counter.step").unwrap() < source.find("fn z").unwrap());
    assert!(source.find("fn z").unwrap() < source.find("fn a").unwrap());
    assert!(outcome.plan.is_none() && outcome.migrations.is_empty());

    let case = Case::load("remove_unknown");
    assert_eq!(rejected(&case.verify(), "E_PATCH_REMOVE_UNKNOWN").details["name"], "absent");
    let case = Case::load("no_op");
    rejected(&case.verify(), "E_PATCH_NOOP");
    let case = Case::load("code_only");
    let code = case.verify();
    assert_ne!(merged(&code).fn_body_hashes["counter.step"], case.live.base.fn_body_hashes["counter.step"]);
    assert!(code.plan.is_none() && code.migrations.is_empty());
}

#[test]
fn inherited_error_points_to_canonical_live_source_and_does_not_consume_base() {
    let case = Case::load("inherited_function_broken");
    let outcome = case.verify();
    let diagnostic = rejected(&outcome, "E_UNKNOWN_FIELD");
    let base = &case.live.base;
    assert_eq!(diagnostic.span.file.as_ref(), format!("<live:counter@{}>", &base.ir_hash[..8]).as_str());
    assert_eq!(diagnostic.details["inherited"], true);
    assert_eq!(diagnostic.details["field"], "count");
    assert_eq!(diagnostic.details["fields"], json!(["total"]));
    assert!(diagnostic.message.contains("inherited"));
    let prefix = "return s.";
    let start = base.source.find("return s.count").unwrap() + prefix.len();
    assert_eq!(diagnostic.span.start, start);
    assert_eq!(slice(&base.source, &diagnostic.span), "count");
    let before = &base.source[..start];
    assert_eq!(diagnostic.span.line, before.lines().count());
    assert_eq!(diagnostic.span.col, before.lines().last().unwrap().chars().count() + 1);
    assert_eq!(diagnostic.span.end_line, diagnostic.span.line);
    assert_eq!(diagnostic.span.end_col, diagnostic.span.col + "count".len());

    let fixed = format!("{}\n    remove fn is_positive;\n}}", case.source.trim_end().strip_suffix('}').unwrap());
    let outcome = case.live.verify(&fixed, &case.file, &[]);
    let new = merged(&outcome);
    assert_eq!(new.manifest.base_ir_hash.as_deref(), Some(base.ir_hash.as_str()));
    assert!(!new.manifest.functions.contains_key("is_positive"));
    assert!(outcome.plan.is_some());
}

#[test]
fn patch_invariants_are_inherited_replaced_or_cleared() {
    for (name, expected) in [
        ("invariant_inherited", &["state.count >= 0"][..]),
        ("invariant_replaced", &["state.count <= 4"][..]),
        ("invariant_cleared", &[][..]),
    ] {
        let case = Case::load(name);
        let outcome = case.verify();
        let found: Vec<_> = merged(&outcome).manifest.invariants.iter().map(|i| i.expr.as_str()).collect();
        assert_eq!(found, expected, "{name}");
    }
    for name in ["invariant_clear_repeated", "invariant_clear_then_replace", "invariant_replace_then_clear"] {
        let case = Case::load(name);
        let outcome = case.verify();
        let diagnostic = rejected(&outcome, "E_PATCH_INVARIANT_LIST");
        assert_eq!(diagnostic.span.file.as_ref(), case.file.as_str());
    }
}

#[test]
fn caps_report_only_missing_authority_and_use_both_grant_lists() {
    let case = Case::load("capability_escalation");
    let patch = case.source.replace("caps: [log];", "caps: [log, clock];");
    let verify = |granted: &[String], extra: &[String]| {
        case.live.verify_with_grants(&patch, &case.file, granted, extra, &Options::default())
    };
    let outcome = verify(&[], &[]);
    assert_eq!(rejected(&outcome, "E_PATCH_CAP_ESCALATION").details["missing"], json!(["clock", "log"]));
    let outcome = verify(&["clock".into()], &[]);
    assert_eq!(rejected(&outcome, "E_PATCH_CAP_ESCALATION").details["missing"], json!(["log"]));
    let outcome = verify(&["clock".into()], &["log".into()]);
    assert_eq!(merged(&outcome).manifest.caps, ["clock", "log"]);
}

#[test]
fn migration_and_hook_diagnostics_include_the_failing_contract() {
    let live = Live::new(include_str!("../../zorn-syntax/tests/fmt/counter.zorn"), "counter.zorn");
    let patch = live.template(r#"patch counter base #{{ir_hash}} {
        struct CounterState { count: u64, boost: i64 }
        remove invariants;
        fn counter.init() -> CounterState { return CounterState { count: 0, boost: 1 }; }
        fn counter.step(inout s: CounterState, dt: f64) -> void {}
    }"#);
    let outcome = live.verify(&patch, "shape.zorn", &[]);
    let details = &rejected(&outcome, "E_PATCH_MISSING_MIGRATE").details;
    assert_eq!(details["from_type"], "CounterState");
    assert_eq!(details["to_type"], "CounterState");
    assert_eq!(details["added_fields"], json!(["boost"]));
    assert_eq!(details["removed_fields"], json!(["step_size"]));
    assert_eq!(details["retyped_fields"], json!([{"field":"count", "from":"i64", "to":"u64"}]));

    let case = Case::load("migrate_unknown_type");
    let outcome = case.verify();
    let details = &rejected(&outcome, "E_MIGRATE_UNKNOWN_TYPE").details;
    assert_eq!(*details, json!({"type":"Missing", "expected":null, "actual":case.live.base.manifest.state_type_hash}));

    let case = Case::load("migrate_impure");
    assert_eq!(rejected(&case.verify(), "E_IMPURE_MIGRATE").details, json!({"callee":"zorn_log_i64", "caps":["log"]}));
    let case = Case::load("migrate_unknown_old_field");
    let outcome = case.verify();
    let diagnostic = rejected(&outcome, "E_UNKNOWN_FIELD");
    assert_eq!(diagnostic.details, json!({"type":"CounterState", "field":"total", "fields":["count"]}));
    assert_eq!(diagnostic.span.file.as_ref(), case.file.as_str());
    assert_eq!(slice(&case.source, &diagnostic.span), "total");
    let case = Case::load("migrate_mutates_old");
    let outcome = case.verify();
    let details = &rejected(&outcome, "E_MUTATE_IN").details;
    assert_eq!(details["place"], "old.count");
    assert_eq!(details["binding"], "old");

    let case = Case::load("migrate_duplicate");
    assert_eq!(rejected(&case.verify(), "E_MIGRATE_DUPLICATE").details, json!({
        "from_type":"CounterState", "to_type":"CounterState",
    }));
    let case = Case::load("same_hash_root_repair");
    let patch = case.source.replace("return CounterState { count: old.count * 2 };", "assert old.count >= 0;");
    rejected(&case.live.verify(&patch, &case.file, &[]), "E_MISSING_RETURN");

    let case = Case::load("bad_hook_signature");
    assert_eq!(rejected(&case.verify(), "E_PATCH_BAD_HOOK_SIG").details, json!({
        "function":"counter.step", "expected":"fn counter.step(inout CounterState, f64) -> void",
        "found":"fn counter.step(in CounterState, f64) -> void",
    }));
}

#[test]
fn failed_spread_lists_every_underivable_field_without_consuming_the_base() {
    let case = Case::load("underivable_field");
    let patch = case.source.replace("count: i64", "count: u64");
    let outcome = case.live.verify(&patch, &case.file, &[]);
    let diagnostic = rejected(&outcome, "E_MIGRATE_UNDERIVABLE");
    assert_eq!(slice(&patch, &diagnostic.span), "..");
    assert_eq!(diagnostic.details, json!({
        "fields": ["count", "boost"],
        "failures": {
            "boost": {"reason":"missing", "to":"i64"},
            "count": {"from_type":"i64", "to_type":"u64"}
        }
    }));

    // Live::verify compares the live IR byte-for-byte with the initial base on each call.
    let viable = patch.replace("..old", "count: cast<u64>(old.count), boost: 3");
    let outcome = case.live.verify(&viable, &case.file, &[]);
    assert_eq!(merged(&outcome).manifest.base_ir_hash.as_deref(), Some(case.live.base.ir_hash.as_str()));
    assert_eq!(root(&outcome, &case.live, MigrationKind::User), 0);
    let [migration] = outcome.migrations.as_slice() else { panic!("{:?}", outcome.migrations) };
    assert_eq!(migration.plan_index, 0);
}

#[test]
fn new_state_rechecks_invariants_and_all_lifecycle_signatures() {
    let case = Case::load("invariant_inherited");
    let patch = fs::read_to_string(corpus_dir().join("renamed_field/patch.zorn")).unwrap();
    let outcome = case.live.verify(&case.live.template(&patch), &case.file, &[]);
    let diagnostic = rejected(&outcome, "E_UNKNOWN_FIELD");
    assert_eq!(diagnostic.details["type"], "Tally");
    assert_eq!(diagnostic.details["field"], "count");
    assert_eq!(diagnostic.details["inherited"], true);
    assert_eq!(diagnostic.span.file.as_ref(), format!("<live:counter@{}>", &case.live.base.ir_hash[..8]).as_str());
    assert_eq!(slice(&case.live.base.source, &diagnostic.span), "count");

    for (item, hook, expected, found) in [
        ("remove fn counter.init;", "counter.init", "fn counter.init() -> CounterState", None),
        ("fn counter.destroy(in s: CounterState) -> void {}", "counter.destroy",
            "fn counter.destroy(inout CounterState) -> void", Some("fn counter.destroy(in CounterState) -> void")),
    ] {
        let patch = format!("patch counter base #{} {{ {item} }}", case.live.base.ir_hash);
        let outcome = case.live.verify(&patch, &case.file, &[]);
        let details = &rejected(&outcome, "E_PATCH_BAD_HOOK_SIG").details;
        assert_eq!(details["function"], hook);
        assert_eq!(details["expected"], expected);
        assert_eq!(details["found"], json!(found));
    }
}

fn ordered_steps(plan: &MigrationPlan) -> Vec<(&str, &str, MigrationKind)> {
    plan.plan.iter().map(|s| (s.from_type.as_str(), s.to_type.as_str(), s.kind)).collect()
}

fn root(outcome: &PatchOutcome, live: &Live, kind: MigrationKind) -> usize {
    let new = merged(outcome);
    let plan = outcome.plan.as_ref().expect("missing migration plan");
    let index = plan.plan.len() - 1;
    let root = &plan.plan[index];
    assert_eq!(root.kind, kind);
    assert_eq!(root.from_type, live.base.manifest.state_type);
    assert_eq!(root.to_type, new.manifest.state_type);
    assert_eq!(plan.from_state_hash, live.base.manifest.state_type_hash);
    assert_eq!(plan.to_state_hash, new.manifest.state_type_hash);
    for s in &plan.plan {
        assert_eq!(s.from, live.ir.types[&s.from_type].type_hash);
        assert_eq!(new.manifest.types[&s.to].name, s.to_type);
    }
    assert_eq!(root.from, plan.from_state_hash);
    assert_eq!(root.to, plan.to_state_hash);
    index
}

fn slots<'a>(migration: &CheckedMigrate, source: &'a str) -> Vec<&'a str> {
    let PatchItemKind::Migrate { body, .. } = &migration.body.decl.kind else { panic!("expected a migrate body") };
    let mut slots = Vec::new();
    visit_block_exprs(body, |expr| slots.push(slice(source, &expr.span)));
    assert_eq!(slots.len(), migration.body.expression_types.len());
    slots
}

#[test]
fn worked_counter_example_records_lineage_and_typed_spread() {
    let live = Live::new(include_str!("../../zorn-syntax/tests/fmt/counter.zorn"), "counter.zorn");
    let source = include_str!("../../zorn-syntax/tests/fmt/patch_v2.zorn");
    let outcome = live.verify(source, "patch_v2.zorn", &[]);
    assert!(errors(&outcome.diagnostics).is_empty(),
        "counter base IR #{}, CounterState #{}: {:?}", live.base.ir_hash,
        live.base.manifest.state_type_hash, outcome.diagnostics);
    assert_eq!(merged(&outcome).manifest.base_ir_hash.as_deref(), Some(live.base.ir_hash.as_str()));
    let root = root(&outcome, &live, MigrationKind::User);
    let plan = outcome.plan.as_ref().unwrap();
    let identity = 0;
    assert_eq!(ordered_steps(plan), [("i64", "i64", MigrationKind::Identity),
        ("CounterState", "CounterState", MigrationKind::User)]);
    let [migration] = outcome.migrations.as_slice() else { panic!("expected one checked user conversion") };
    assert_eq!(migration.plan_index, root);
    let slots = slots(migration, source);
    let literal = slots.iter().position(|&s| s == "CounterState { multiplier: 2, ..old }").unwrap();
    assert_eq!(migration.body.expression_types[literal], "CounterState");
    assert_eq!(migration.body.field_conversions[&literal], [
        ("count".to_owned(), identity), ("step_size".to_owned(), identity),
    ]);
}

#[test]
fn field_rename_records_explicit_conversion_and_old_vs_new_types() {
    let case = Case::load("renamed_field");
    let outcome = case.verify();
    let root = root(&outcome, &case.live, MigrationKind::User);
    let identity = 0;
    assert_eq!(ordered_steps(outcome.plan.as_ref().unwrap()), [("i64", "i64", MigrationKind::Identity),
        ("CounterState", "Tally", MigrationKind::User)]);
    let [migration] = outcome.migrations.as_slice() else { panic!("expected one checked user conversion") };
    assert_eq!(migration.plan_index, root);
    let slots = slots(migration, &case.source);
    let conversion = slots.iter().position(|&s| s == "migrate(in old.count)").unwrap();
    let old = slots.iter().position(|&s| s == "old").unwrap();
    assert_eq!(migration.body.conversions.len(), 1);
    assert_eq!(migration.body.conversions[&conversion], identity);
    assert_eq!(migration.body.expression_types[conversion], "i64");
    assert_eq!(migration.body.expression_types[old], format!("CounterState#{}", case.live.base.manifest.state_type_hash));
    assert_eq!(merged(&outcome).manifest.state_type, "Tally");
}

#[test]
fn enum_derivation_maps_variant_names_through_arrays_and_options() {
    let case = Case::load("enum_added_variant");
    let outcome = case.verify();
    root(&outcome, &case.live, MigrationKind::DerivedStruct);
    assert_eq!(ordered_steps(outcome.plan.as_ref().unwrap()), [
        ("Mode", "Mode", MigrationKind::DerivedEnum),
        ("Option<Mode>", "Option<Mode>", MigrationKind::Option),
        ("[Option<Mode>; 3]", "[Option<Mode>; 3]", MigrationKind::Array),
        ("CounterState", "CounterState", MigrationKind::DerivedStruct),
    ]);
    assert!(outcome.migrations.is_empty());

    let case = Case::load("enum_removed_variant");
    let without_user = format!("{}\n}}", case.source.split_once("    migrate Mode#").unwrap().0);
    let outcome = case.live.verify(&without_user, &case.file, &[]);
    let details = &rejected(&outcome, "E_MIGRATE_UNDERIVABLE").details;
    assert_eq!(details["missing_variants"], json!(["Retired"]));
    let outcome = case.verify();
    root(&outcome, &case.live, MigrationKind::DerivedStruct);
    let user = 0;
    assert_eq!(ordered_steps(outcome.plan.as_ref().unwrap()), [
        ("Mode", "Mode", MigrationKind::User),
        ("CounterState", "CounterState", MigrationKind::DerivedStruct),
    ]);
    let [migration] = outcome.migrations.as_slice() else { panic!("expected one checked user conversion") };
    assert_eq!(migration.plan_index, user);
    let hash = &case.live.ir.types["Mode"].type_hash;
    assert_eq!(migration.body.old_types["Mode"], *hash);
    let slots = slots(migration, &case.source);
    let old = slots.iter().position(|&s| s == "old").unwrap();
    let new = slots.iter().position(|&s| s == "Mode::Ready").unwrap();
    assert_eq!(migration.body.expression_types[old], format!("Mode#{hash}"));
    assert_eq!(migration.body.expression_types[new], "Mode");
}

#[test]
fn same_name_reordered_fields_plan_nested_repair_in_dependency_order() {
    use MigrationKind::*;
    let live = Live::new(r#"
struct Leaf { value: i64 }
struct Envelope { leaf: Leaf }
struct Detached { value: i64 }
struct State { tag: u16, wrapped: [Option<Envelope>; 2], spare: u8 }
cell c { state: State; caps: []; }
fn c.init() -> State {
    return State { tag: 1, wrapped: [Some(Envelope { leaf: Leaf { value: 2 } }), None], spare: 3 };
}
fn c.step(inout s: State, dt: f64) -> void {}
"#, "nested.zorn");
    let patch = live.template(r#"patch c base #{{ir_hash}} {
        struct State { spare: u8, wrapped: [Option<Envelope>; 2], tag: u16 }
        migrate Leaf#{{type_hash:Leaf}} -> Leaf (old) { return Leaf { value: old.value + 1 }; }
        migrate Detached#{{type_hash:Detached}} -> Detached (old) { return Detached { value: old.value + 1 }; }
    }"#);
    let outcome = live.verify(&patch, "nested_patch.zorn", &[]);
    root(&outcome, &live, DerivedStruct);
    let plan = outcome.plan.as_ref().unwrap();
    assert_ne!(plan.from_state_hash, plan.to_state_hash);
    assert_eq!(ordered_steps(plan), [
        ("u8", "u8", Identity),
        ("Leaf", "Leaf", User),
        ("Envelope", "Envelope", DerivedStruct),
        ("Option<Envelope>", "Option<Envelope>", Option),
        ("[Option<Envelope>; 2]", "[Option<Envelope>; 2]", Array),
        ("u16", "u16", Identity),
        ("State", "State", DerivedStruct),
    ]);
    assert_eq!(plan.plan[1].from, plan.plan[1].to, "the nested block repairs an unchanged type");
    let [repair] = outcome.migrations.as_slice() else { panic!("{:?}", outcome.migrations) };
    assert_eq!(repair.plan_index, 1);
    let unused: Vec<_> = outcome.diagnostics.iter().filter(|d| d.code == "W_MIGRATE_UNUSED").collect();
    let [warning] = unused.as_slice() else { panic!("{:?}", outcome.diagnostics) };
    assert_eq!(warning.severity, Severity::Warning);
    assert_eq!(warning.details, json!({"from_type":"Detached", "to_type":"Detached"}));
}

#[test]
fn arena_elements_are_migrated_even_when_the_root_hash_is_unchanged() {
    use MigrationKind::*;
    for (name, target, same_hash) in [
        ("arena_preserves_handles", "Particle", false),
        ("arena_retargets_handles", "Grain", false),
        ("same_hash_arena_repair", "Particle", true),
    ] {
        let case = Case::load(name);
        let outcome = if name == "arena_preserves_handles" {
            let patch = case.live.template(r#"patch counter base #{{ir_hash}} {
                struct Particle { mass: i64, drag: f64, energy: f64 }

                fn counter.init() -> ArenaState {
                    let mut parts: Arena<Particle> = arena_new();
                    let h = arena_alloc(inout parts, Particle { mass: 5, drag: 0.1, energy: 0.0 });
                    return ArenaState { parts: move parts, first: h, other: None, stale: h, total: 0, reused: [None; 2] };
                }

                migrate Particle#{{type_hash:Particle}} -> Particle (old) {
                    return Particle { drag: 0.1, energy: 0.0, ..old };
                }
            }"#);
            case.live.verify(&patch, &case.file, &[])
        } else {
            case.verify()
        };
        root(&outcome, &case.live, DerivedStruct);
        let plan = outcome.plan.as_ref().unwrap();
        let (expected, user): (&[(&str, &str, MigrationKind)], usize) = match name {
            "arena_preserves_handles" => (&[
                ("i64", "i64", Identity),
                ("Particle", "Particle", User),
                ("Arena<Particle>", "Arena<Particle>", Arena),
                ("Handle<Particle>", "Handle<Particle>", Identity),
                ("Option<Handle<Particle>>", "Option<Handle<Particle>>", Identity),
                ("[Option<Handle<Particle>>; 2]", "[Option<Handle<Particle>>; 2]", Identity),
                ("ArenaState", "ArenaState", DerivedStruct),
            ], 1),
            "arena_retargets_handles" => (&[
                ("Particle", "Grain", User),
                ("Arena<Particle>", "Arena<Grain>", Arena),
                ("Handle<Particle>", "Handle<Grain>", Handle),
                ("i64", "i64", Identity),
                ("ArenaState", "ArenaState", DerivedStruct),
            ], 0),
            _ => (&[
                ("Particle", "Particle", User),
                ("Arena<Particle>", "Arena<Particle>", Arena),
                ("Handle<Particle>", "Handle<Particle>", Identity),
                ("i64", "i64", Identity),
                ("ArenaState", "ArenaState", DerivedStruct),
            ], 0),
        };
        assert_eq!(ordered_steps(plan), expected, "{name}");
        assert_eq!(plan.from_state_hash == plan.to_state_hash, same_hash, "{name}");
        assert_eq!(outcome.migrations.iter().map(|m| m.plan_index).collect::<Vec<_>>(), [user]);
        if target != "Particle" {
            let patch = format!("{}}}", case.source.split_once("    migrate Particle#").unwrap().0);
            let outcome = case.live.verify(&patch, &case.file, &[]);
            let details = &rejected(&outcome, "E_MIGRATE_UNDERIVABLE").details;
            assert!(details["causes"].as_array().unwrap().contains(
                &json!({"from_type":"Handle<Particle>", "to_type":"Handle<Grain>"})), "{details}");
        }
        if same_hash {
            assert_eq!(merged(&outcome).ir_hash, case.live.base.ir_hash);
        }
    }

    let case = Case::load("same_hash_root_repair");
    let outcome = case.verify();
    assert_eq!(root(&outcome, &case.live, MigrationKind::User), 0);
    assert_eq!(merged(&outcome).ir_hash, case.live.base.ir_hash);
}

#[test]
fn sequences_derive_changed_elements_recursively_and_keep_identity_for_unchanged_elements() {
    use MigrationKind::*;
    let live = Live::new(r#"
        struct Entry { value: i64 }
        struct State { entries: Seq<Seq<Entry>>, unchanged: Seq<Bytes> }
        cell c { state: State; caps: []; }
        fn c.init() -> State { return State { entries: seq_new(), unchanged: seq_new() }; }
        fn c.step(inout s: State, dt: f64) -> void {}
    "#, "seq-base.zorn");
    let patch = live.template(r#"
        patch c base #{{ir_hash}} {
            struct Entry { value: i64, valid: bool }
            migrate Entry#{{type_hash:Entry}} -> Entry (old) {
                return Entry { value: old.value, valid: true };
            }
        }
    "#);
    let outcome = live.verify(&patch, "seq-patch.zorn", &[]);
    root(&outcome, &live, DerivedStruct);
    let plan = outcome.plan.as_ref().unwrap();
    assert_eq!(ordered_steps(plan), [
        ("Entry", "Entry", User),
        ("Seq<Entry>", "Seq<Entry>", Seq),
        ("Seq<Seq<Entry>>", "Seq<Seq<Entry>>", Seq),
        ("Seq<Bytes>", "Seq<Bytes>", Identity),
        ("State", "State", DerivedStruct),
    ]);
}

#[test]
fn handles_retarget_through_derived_composite_element_conversions() {
    use MigrationKind::*;
    // §4.9 rule 3: `M(Option<Particle>, Option<Grain>)` is derived from the `Particle -> Grain` block,
    // so handles to the optional elements are retargeted with the arena (and copy their bits).
    let case = Case::load("arena_retargets_optional_handles");
    let outcome = case.verify();
    root(&outcome, &case.live, DerivedStruct);
    let plan = outcome.plan.as_ref().unwrap();
    assert_eq!(ordered_steps(plan), [
        ("Particle", "Grain", User),
        ("Option<Particle>", "Option<Grain>", Option),
        ("Arena<Option<Particle>>", "Arena<Option<Grain>>", Arena),
        ("Handle<Option<Particle>>", "Handle<Option<Grain>>", Handle),
        ("i64", "i64", Identity),
        ("bool", "bool", Identity),
        ("ArenaState", "ArenaState", DerivedStruct),
    ]);
    assert_eq!(outcome.migrations.iter().map(|m| m.plan_index).collect::<Vec<_>>(), [0]);

    // Without the block the element map is not defined; the handle failure names the element's cause.
    let patch = format!("{}}}", case.source.split_once("    migrate Particle#").unwrap().0);
    let outcome = case.live.verify(&patch, &case.file, &[]);
    let details = &rejected(&outcome, "E_MIGRATE_UNDERIVABLE").details;
    let causes = details["causes"].as_array().unwrap();
    assert!(causes.contains(&json!({"from_type":"Handle<Option<Particle>>", "to_type":"Handle<Option<Grain>>"})), "{details}");
    assert!(causes.contains(&json!({"from_type":"Particle", "to_type":"Grain",
        "added_fields":["weight"], "removed_fields":["mass"], "retyped_fields":[]})), "{details}");

    // A handle inside its own renamed element: the element conversion reaches the pair that is still
    // being derived, which counts as defined because the handle conversion never runs it.
    let live = Live::new(r#"
struct Node { mass: i64, next: Handle<Option<Node>> }
struct State { nodes: Arena<Option<Node>>, head: Option<Handle<Option<Node>>> }
cell c { state: State; caps: []; }
fn c.init() -> State { return State { nodes: arena_new(), head: None }; }
fn c.step(inout s: State, dt: f64) -> void {}
"#, "linked.zorn");
    let renamed = r#"patch c base #{{ir_hash}} {
        struct Link { weight: i64, next: Handle<Option<Link>> }
        struct State { nodes: Arena<Option<Link>>, head: Option<Handle<Option<Link>>> }
        fn c.init() -> State { return State { nodes: arena_new(), head: None }; }
        MIGRATE
    }"#;
    for body in ["return Link { weight: old.mass, next: migrate(in old.next) };",
        "return Link { weight: old.mass, next: old.next };"] {
        let migrate = format!("migrate Node#{{{{type_hash:Node}}}} -> Link (old) {{ {body} }}");
        let patch = live.template(&renamed.replace("MIGRATE", &migrate));
        let outcome = live.verify(&patch, "linked_patch.zorn", &[]);
        if body.contains("migrate(") {
            root(&outcome, &live, DerivedStruct);
            let plan = outcome.plan.as_ref().unwrap();
            assert_eq!(ordered_steps(plan), [
                ("Handle<Option<Node>>", "Handle<Option<Link>>", Handle),
                ("Node", "Link", User),
                ("Option<Node>", "Option<Link>", Option),
                ("Arena<Option<Node>>", "Arena<Option<Link>>", Arena),
                ("Option<Handle<Option<Node>>>", "Option<Handle<Option<Link>>>", Option),
                ("State", "State", DerivedStruct),
            ]);
            let [user] = outcome.migrations.as_slice() else { panic!("{:?}", outcome.migrations) };
            assert_eq!(user.plan_index, 1);
            assert_eq!(user.body.conversions.values().copied().collect::<Vec<_>>(), [0], "the body converts the handle");
        } else {
            // A handle of the old element type is not a value of the new type without `migrate`.
            assert_eq!(errors(&outcome.diagnostics), ["E_TYPE_MISMATCH"], "{:?}", outcome.diagnostics);
        }
    }
    let patch = live.template(&renamed.replace("MIGRATE", ""));
    let outcome = live.verify(&patch, "linked_patch.zorn", &[]);
    let details = &rejected(&outcome, "E_MIGRATE_UNDERIVABLE").details;
    assert!(details["causes"].as_array().unwrap().contains(
        &json!({"from_type":"Handle<Option<Node>>", "to_type":"Handle<Option<Link>>"})), "{details}");
}

#[test]
fn unused_migration_warns_only_when_warnings_are_enabled() {
    let case = Case::load("unused_migrate");
    let outcome = case.verify();
    assert_eq!(root(&outcome, &case.live, MigrationKind::Identity), 0);
    assert!(outcome.migrations.is_empty());
    let mut unused = outcome.diagnostics.iter().filter(|d| d.code == "W_MIGRATE_UNUSED");
    let warning = unused.next().expect("unreachable migration must warn");
    assert!(unused.next().is_none());
    assert_eq!((warning.code, warning.severity), ("W_MIGRATE_UNUSED", Severity::Warning));
    assert_eq!(warning.details["from_type"], "Detached");
    assert_eq!(warning.details["to_type"], "Detached");
    let quiet = case.live.verify_with_grants(&case.source, &case.file, &[], &[], &Options { warnings:false });
    assert!(quiet.diagnostics.is_empty(), "{:?}", quiet.diagnostics);
    assert_eq!(merged(&quiet).ir_json, merged(&outcome).ir_json);
}

#[test]
fn copying_an_old_value_requires_the_same_type_identity_not_just_the_same_size() {
    let live = Live::new(include_str!("../../zorn-syntax/tests/fmt/counter.zorn"), "counter.zorn");
    let patch = live.template(r#"patch counter base #{{ir_hash}} {
        struct CounterState { count: i64, step_size: u64 }
        fn counter.step(inout s: CounterState, dt: f64) -> void {}
        migrate CounterState#{{type_hash:CounterState}} -> CounterState (old) { return old; }
    }"#);
    let outcome = live.verify(&patch, "copy.zorn", &[]);
    let diagnostic = rejected(&outcome, "E_TYPE_MISMATCH");
    assert_eq!(slice(&patch, &diagnostic.span), "old");
    assert_eq!(diagnostic.details["expected"], "CounterState");
    assert_eq!(diagnostic.details["found"], format!("CounterState#{}", live.base.manifest.state_type_hash));
}

#[test]
fn payload_enum_derivation_maps_variants_by_name_and_converts_payloads() {
    let case = Case::load("payload_enum_added_variant");
    let outcome = case.verify();
    root(&outcome, &case.live, MigrationKind::DerivedStruct);
    assert_eq!(ordered_steps(outcome.plan.as_ref().unwrap())[..2], [
        ("u64", "u64", MigrationKind::Identity),
        ("Job", "Job", MigrationKind::DerivedEnum),
    ]);

    // The payload struct gains a field: its migrate block converts the active payload.
    let case = Case::load("payload_enum_payload_gains_field");
    let outcome = case.verify();
    root(&outcome, &case.live, MigrationKind::DerivedStruct);
    let steps = ordered_steps(outcome.plan.as_ref().unwrap());
    assert!(steps.contains(&("Task", "Task", MigrationKind::User)), "{steps:?}");
    assert!(steps.contains(&("Job", "Job", MigrationKind::DerivedEnum)), "{steps:?}");
    assert!(steps.contains(&("[Job; 2]", "[Job; 2]", MigrationKind::Array)), "{steps:?}");
    // Without it, the variant whose payload cannot be converted is listed.
    let without_user = format!("{}\n}}", case.source.split_once("    migrate Task#").unwrap().0);
    let outcome = case.live.verify(&without_user, &case.file, &[]);
    let details = &rejected(&outcome, "E_MIGRATE_UNDERIVABLE").details;
    assert_eq!(details["variants"], json!(["Running"]), "{details}");

    // A C-like enum that keeps its unit variants becomes a payload enum by derivation.
    let case = Case::load("enum_gains_payload_variant");
    let outcome = case.verify();
    root(&outcome, &case.live, MigrationKind::DerivedStruct);
    assert!(ordered_steps(outcome.plan.as_ref().unwrap()).contains(&("Mode", "Mode", MigrationKind::DerivedEnum)));
}

#[test]
fn unmappable_payload_variants_are_listed() {
    for (name, variants) in [("payload_enum_removed_variant", json!(["Waiting"])), ("payload_enum_unit_gains_payload", json!(["Waiting"]))] {
        let case = Case::load(name);
        let outcome = case.verify();
        let d = rejected(&outcome, "E_MIGRATE_UNDERIVABLE");
        assert_eq!(d.details["variants"], variants, "{name}: {}", d.details);
        let cause = &d.details["causes"][0];
        assert_eq!((cause["from_type"].as_str(), cause["variants"].clone()), (Some("Job"), variants.clone()), "{name}: {}", d.details);
    }

    // The root state itself: E_PATCH_MISSING_MIGRATE, also when a payload is dropped.
    let base = "enum Job { Waiting, Running(u64) }\ncell jobs { state: Job; caps: []; }\n\
        fn jobs.init() -> Job { return Job::Running(1u64); }\nfn jobs.step(inout s: Job, dt: f64) -> void {}\n";
    let live = Live::new(base, "base.zorn");
    let patch = format!("patch jobs base #{} {{\n    enum Job {{ Waiting, Running }}\n    fn jobs.init() -> Job {{ return Job::Running; }}\n}}", live.base.ir_hash);
    let outcome = live.verify(&patch, "patch.zorn", &[]);
    let d = rejected(&outcome, "E_PATCH_MISSING_MIGRATE");
    assert_eq!(d.details["variants"], json!(["Running"]), "{}", d.details);
    assert!(d.message.contains("unmappable variants: Running"), "{}", d.message);
}

#[test]
fn migrate_bodies_copy_old_payloads_but_cannot_bind_owned_ones() {
    let case = Case::load("migrate_binds_owned_payload");
    let outcome = case.verify();
    let d = rejected(&outcome, "E_PARTIAL_MOVE");
    assert_eq!(d.details["binding"], "values");

    let base = "enum Job { Waiting, Failed(u32) }\ncell jobs { state: Job; caps: []; }\n\
        fn jobs.init() -> Job { return Job::Failed(3u32); }\nfn jobs.step(inout s: Job, dt: f64) -> void {}\n";
    let live = Live::new(base, "base.zorn");
    let hash = &live.ir.types["Job"].type_hash;
    let patch = format!("patch jobs base #{} {{\n    enum Job {{ Waiting, Failed(u64) }}\n    fn jobs.init() -> Job {{ return Job::Failed(3u64); }}\n\
        migrate Job#{hash} -> Job (old) {{\n        match old {{\n            Job#{hash}::Failed(code) => {{ return Job::Failed(cast<u64>(code)); }},\n\
        Job#{hash}::Waiting => {{ return Job::Waiting; }},\n        }}\n    }}\n}}", live.base.ir_hash);
    let outcome = live.verify(&patch, "patch.zorn", &[]);
    root(&outcome, &live, MigrationKind::User);
}
