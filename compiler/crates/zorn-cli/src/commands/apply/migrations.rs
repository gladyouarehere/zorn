use std::{collections::BTreeMap, fmt::Write, fs::{File, Metadata}, io::Read, path::PathBuf};

use zorn_ir::{ProgramIr, TypeLayout};
use zorn_syntax::{Diagnostic, FileKind, PatchDecl, PatchItem, PatchItemKind, Span, diag::Fix, parse_program};
use serde_json::{Value, json};

use crate::output::{EXIT_DIAGNOSTICS, Failure};

pub(super) fn load(path: &str, cell: &str, ir_hash: &str, inputs: Option<&mut Vec<(PathBuf, Metadata)>>)
    -> Result<Vec<PatchItem>, Failure>
{
    let io = |e| Failure::io(path, "read", &e);
    let mut file = File::open(path).map_err(io)?;
    if let Some(inputs) = inputs {
        inputs.push((path.into(), file.metadata().map_err(io)?));
    }
    let mut source = Vec::new();
    file.read_to_end(&mut source).map_err(io)?;
    parse(&source, path, cell, ir_hash)
}

pub(super) fn parse(source: &[u8], path: &str, cell: &str, ir_hash: &str) -> Result<Vec<PatchItem>, Failure> {
    let invalid = |message: &str| Failure::new(EXIT_DIAGNOSTICS, "E_APPLY_MIGRATE_FILE",
        format!("--migrate {path}: {message}"), json!({"path": path}));
    let (ast, diagnostics) = parse_program(source, path);
    let ast = ast.ok_or_else(|| {
        let message = diagnostics.first().map_or("expected one patch declaration", |d| d.message.as_str());
        invalid(message).with_detail("diagnostics", json!(diagnostics))
    })?;
    let FileKind::Patch(patch) = ast.kind else {
        return Err(invalid("expected one patch declaration containing only migrate blocks"));
    };
    if patch.kind.name != cell {
        return Err(invalid("patch names a different cell")
            .with_detail("expected", json!(cell)).with_detail("actual", json!(patch.kind.name)));
    }
    if !ir_hash.starts_with(&patch.kind.base) {
        return Err(invalid("patch base does not match the base program's IR hash")
            .with_detail("expected", json!(ir_hash)).with_detail("actual", json!(patch.kind.base)));
    }
    if let Some(item) = patch.kind.items.iter().find(|item| !matches!(item.kind, PatchItemKind::Migrate { .. })) {
        return Err(invalid("patch may contain only migrate blocks").with_detail("span", json!(item.span)));
    }
    Ok(patch.kind.items)
}

pub(super) fn add_fixes(diagnostics: &mut [Diagnostic], live: &ProgramIr, edited: &ProgramIr, anchor: &PatchDecl) {
    for diagnostic in diagnostics.iter_mut().filter(|d| matches!(d.code, "E_PATCH_MISSING_MIGRATE" | "E_MIGRATE_UNDERIVABLE")) {
        let mut pairs = Pairs::new();
        collect(&diagnostic.details, live, edited, &mut pairs);
        let mut blocks = String::new();
        for (&(from, to), &details) in &pairs {
            write_block(&mut blocks, &live.types[from], &edited.types[to], details, live, edited, &pairs);
        }
        if blocks.is_empty() { continue; }
        diagnostic.fixes.push(Fix {
            span: Span { file: "<migration.zorn>".into(), start: 0, end: 0, line: 1, col: 1, end_line: 1, end_col: 1 },
            replacement: format!("patch {} base #{} {{\n{blocks}}}\n", anchor.name, anchor.base),
            description: "Complete this migration skeleton and pass it with --migrate".into(),
        });
    }
}

type Pair<'a> = (&'a str, &'a str);
type Pairs<'a> = BTreeMap<Pair<'a>, Option<&'a Value>>;

fn collect<'a>(details: &'a Value, live: &'a ProgramIr, edited: &'a ProgramIr, pairs: &mut Pairs<'a>) {
    if let Some((from, to)) = details["from_type"].as_str().zip(details["to_type"].as_str())
        && details["reason"] != "cycle"
        && let Some((a, b)) = live.types.get(from).zip(edited.types.get(to))
    {
        if named(a) && named(b) {
            pairs.insert((from, to), Some(details));
        } else if a.kind == "handle" && b.kind == "handle"
            && let Some((a, b)) = a.elem.as_deref().zip(b.elem.as_deref())
            && live.types.get(a).is_some_and(named) && edited.types.get(b).is_some_and(named)
        {
            // Retargeting a handle requires a declared conversion of its element types.
            pairs.entry((a, b)).or_insert(None);
        }
    }
    for cause in details["causes"].as_array().into_iter().flatten()
        .chain(details["failures"].as_object().into_iter().flat_map(|failures| failures.values()))
    {
        collect(cause, live, edited, pairs);
    }
}

fn named(ty: &TypeLayout) -> bool { matches!(ty.kind.as_str(), "struct" | "enum" | "payload_enum") }

fn is_enum(ty: &TypeLayout) -> bool { matches!(ty.kind.as_str(), "enum" | "payload_enum") }

fn variant_payload<'a>(ty: &'a TypeLayout, variant: &str) -> Option<&'a str> {
    (ty.kind == "payload_enum")
        .then(|| ty.fields.iter().find(|f| f.name == variant).map(|f| f.ty.as_str()))
        .flatten()
}

fn covered<'a>(mut pair: Pair<'a>, live: &'a ProgramIr, edited: &'a ProgramIr, pairs: &Pairs<'a>) -> bool {
    loop {
        if pairs.contains_key(&pair) { return true; }
        let (a, b) = (&live.types[pair.0], &edited.types[pair.1]);
        match (a.kind.as_str(), b.kind.as_str()) {
            ("array", "array") if a.count == b.count => {}
            ("option", "option") | ("arena", "arena") | ("handle", "handle") | ("seq", "seq") => {}
            _ => return false,
        }
        pair = (a.elem.as_deref().unwrap(), b.elem.as_deref().unwrap());
    }
}

fn write_block<'a>(out: &mut String, from: &'a TypeLayout, to: &'a TypeLayout, details: Option<&Value>,
    live: &'a ProgramIr, edited: &'a ProgramIr, pairs: &Pairs<'a>,
) {
    let (old, new) = (&from.name, &to.name);
    let hash = &from.type_hash;
    if is_enum(to) {
        write_enum_block(out, from, to, details, live, edited, pairs);
        return;
    }

    let same_shape = from.kind == "struct" && old == new && from.fields.len() == to.fields.len()
        && to.fields.iter().all(|field| from.fields.iter().any(|f| f.name == field.name));
    let (mut retained, mut missing): (Vec<_>, Vec<_>) = to.fields.iter().partition(|field| {
        if from.kind != "struct" { return false; }
        let Some(prev) = from.fields.iter().find(|f| f.name == field.name) else { return false; };
        let failed = details.and_then(|d| d["retyped_fields"].as_array())
            .is_some_and(|fields| fields.iter().any(|f| f["field"].as_str() == Some(field.name.as_str())));
        (!failed && ((same_shape && details.is_some())
            || live.types[&prev.ty].type_hash == edited.types[&field.ty].type_hash))
            || covered((&prev.ty, &field.ty), live, edited, pairs)
    });
    if missing.is_empty() {
        if same_shape && details.is_some() { return; }
        // A drop or rename can otherwise yield an already-applicable scaffold.
        missing.push(retained.pop().expect("structs have at least one field"));
    }
    writeln!(out, "    migrate {old}#{hash} -> {new} (old) {{").unwrap();
    for field in missing {
        writeln!(out, "        // Set {}: {}.", field.name, field.ty).unwrap();
    }
    // An active spread tries every omitted field instead of reporting E_MISSING_FIELD.
    if from.kind == "struct" {
        out.push_str("        // Once the missing fields are set, ..old can supply the retained fields.\n");
    }
    writeln!(out, "        return {new} {{").unwrap();
    for field in retained {
        let name = &field.name;
        writeln!(out, "            {name}: migrate(in old.{name}),").unwrap();
    }
    out.push_str("        };\n    }\n");
}

fn write_enum_block<'a>(out: &mut String, from: &'a TypeLayout, to: &'a TypeLayout, details: Option<&Value>,
    live: &'a ProgramIr, edited: &'a ProgramIr, pairs: &Pairs<'a>,
) {
    let (old, new) = (&from.name, &to.name);
    let hash = &from.type_hash;
    if !is_enum(from) {
        writeln!(out, "    migrate {old}#{hash} -> {new} (old) {{").unwrap();
        writeln!(out, "        // Return a {new} value for every input.\n    }}").unwrap();
        return;
    }

    let derivable = |variant: &str| -> bool {
        if old != new || !to.variants.iter().any(|v| v == variant) { return false; }
        match (variant_payload(from, variant), variant_payload(to, variant)) {
            (None, None) => true,
            (Some(p), Some(q)) => {
                let failed = details.and_then(|d| d["variants"].as_array())
                    .is_some_and(|vs| vs.iter().any(|v| v.as_str() == Some(variant)));
                (!failed && (details.is_some() || live.types[p].type_hash == edited.types[q].type_hash))
                    || covered((p, q), live, edited, pairs)
            }
            _ => false,
        }
    };

    // If rule 4 derives the enum once nested conversions in `pairs` are written,
    // skip emitting an enum migrate block (required when an owned payload is preserved).
    if old == new && details.is_some() && from.variants.iter().all(|v| derivable(v)) {
        return;
    }

    writeln!(out, "    migrate {old}#{hash} -> {new} (old) {{").unwrap();
    out.push_str("        match old {\n");
    for variant in &from.variants {
        let old_p = variant_payload(from, variant);
        let in_new = to.variants.iter().any(|v| v == variant);
        let new_p = in_new.then(|| variant_payload(to, variant)).flatten();
        match old_p {
            None => {
                writeln!(out, "            {old}#{hash}::{variant} => {{").unwrap();
                if derivable(variant) {
                    writeln!(out, "                return {new}::{variant};").unwrap();
                } else if old != new {
                    writeln!(out, "                // Map old variant {variant} to a {new} value.").unwrap();
                } else if !in_new {
                    writeln!(out, "                // Variant {variant} was removed; return a {new} value.").unwrap();
                } else if let Some(q) = new_p {
                    writeln!(out, "                // Variant {variant} now carries a {q} payload; return a {new} value.").unwrap();
                } else {
                    writeln!(out, "                // Return a {new} value.").unwrap();
                }
                out.push_str("            },\n");
            }
            Some(p) if live.types[p].copy => {
                writeln!(out, "            {old}#{hash}::{variant}(x) => {{").unwrap();
                if derivable(variant) {
                    writeln!(out, "                return {new}::{variant}(migrate(in x));").unwrap();
                } else if old != new {
                    writeln!(out, "                // Map old variant {variant}({p}) to a {new} value.").unwrap();
                } else if !in_new {
                    writeln!(out, "                // Variant {variant}({p}) was removed; return a {new} value.").unwrap();
                } else if let Some(q) = new_p {
                    writeln!(out, "                // Convert payload x: {p} to {q} and return a {new} value.").unwrap();
                } else {
                    writeln!(out, "                // Variant {variant} no longer carries a {p} payload; return a {new} value.").unwrap();
                }
                out.push_str("            },\n");
            }
            Some(p) => {
                writeln!(out, "            {old}#{hash}::{variant}(_) => {{").unwrap();
                writeln!(out, "                // Payload {p} is Owned and cannot be bound here (E_PARTIAL_MOVE); preserving owned payloads requires a derived conversion (DESIGN.md §10.6.3), or return a {new} value.").unwrap();
                out.push_str("            },\n");
            }
        }
    }
    out.push_str("        }\n    }\n");
}

#[cfg(test)]
mod tests {
    use zorn_check::{Options, Platform, diff::derive_patch, verify_patch};
    use zorn_ir::MigrationKind;
    use zorn_syntax::{Patch, fmt_program};

    use super::*;

    fn checked(source: &str) -> ProgramIr {
        crate::pipeline::check(&mut crate::output::Ctx::new(false, None),
            parse_program(source, "program.zorn").0.unwrap()).unwrap()
    }

    fn scaffold_for(base_src: &str, edited_src: &str, expected_code: &str) -> (ProgramIr, String, Patch, String) {
        let live = checked(base_src);
        let edited = checked(edited_src);
        let base = zorn_ir::finalize(&live, None).unwrap();
        let derived = derive_patch(&live, &edited, &[]).unwrap().patch;
        let mut diagnostics = verify_patch(&live, &[], &[], &derived, Platform::base(), &Options::default()).diagnostics;
        add_fixes(&mut diagnostics, &live, &edited, &derived.kind);
        let d = diagnostics.iter().find(|d| d.code == expected_code)
            .unwrap_or_else(|| panic!("expected {expected_code}, got {diagnostics:?}"));
        let scaffold = d.fixes[0].replacement.clone();
        (live, base.ir_hash, derived, scaffold)
    }

    #[test]
    fn migration_file_only_accepts_live_migrate_blocks() {
        let accepts = |source: &str| parse(source.as_bytes(), "m.zorn", "c", "abcdef0123456789");
        let items = accepts("patch c base #abcdef01 { migrate S#01234567 -> S (old) {} }").unwrap();
        assert_eq!(items[0].span.file.as_ref(), "m.zorn");
        for rejected in ["struct S { x: i64 }", "patch other base #abcdef01 {}",
            "patch c base #12345678 {}", "patch c base #abcdef01 { remove invariants; }",
            "patch c base #invalid {}"]
        {
            assert_eq!(accepts(rejected).unwrap_err().code, "E_APPLY_MIGRATE_FILE", "{rejected}");
        }
    }

    #[test]
    fn scaffold_round_trips_and_rejects_an_omitted_nested_field() {
        fn patch(source: &str) -> Patch {
            let FileKind::Patch(patch) = parse_program(source, "patch.zorn").0.unwrap().kind else { unreachable!() };
            patch
        }
        let program = "struct Inner { keep: i64, value: i64 }
            struct State { a: Option<Inner>, b: Option<Inner> }
            cell c { state: State; }
            fn c.init() -> State { return State { a: None, b: None }; }
            fn c.step(inout s: State, dt: f64) -> void {}";
        let live = checked(program);
        let edited = checked(&program.replace("value: i64", "value: u64"));
        let base = zorn_ir::finalize(&live, None).unwrap();
        let source = format!("patch c base #{} {{ struct Inner {{ keep: i64, value: u64 }} }}", base.ir_hash);
        let verify = |patch: &Patch| verify_patch(&live, &[], &[], patch, Platform::base(), &Options::default());
        let mut derived = patch(&source);
        let mut diagnostics = verify(&derived).diagnostics;
        add_fixes(&mut diagnostics, &live, &edited, &derived.kind);
        let d = diagnostics.iter().find(|d| d.code == "E_MIGRATE_UNDERIVABLE").unwrap();
        let scaffold = &d.fixes[0].replacement;
        let ast = parse_program(scaffold, "m.zorn").0.unwrap();
        let canonical = fmt_program(&ast);
        let blocks = parse(canonical.as_bytes(), "m.zorn", "c", &base.ir_hash).unwrap();
        let [block] = blocks.as_slice() else { panic!("expected one nested block for both fields") };
        let PatchItemKind::Migrate { old, new, .. } = &block.kind else { unreachable!() };
        assert_eq!((old.name.as_str(), new.as_str()), ("Inner", "Inner"));
        assert_eq!(old.hash.as_deref(), Some(live.types["Inner"].type_hash.as_str()));
        derived.kind.items.extend(blocks);
        let incomplete = verify(&derived);
        assert!(incomplete.merged.is_none());
        assert!(incomplete.diagnostics.iter().any(|d| d.code == "E_MISSING_FIELD" && d.details["missing"] == json!(["value"])));

        let completed = scaffold.replace("return Inner {", "return Inner { value: cast<u64>(old.value),");
        let mut derived = patch(&source);
        derived.kind.items.extend(parse(completed.as_bytes(), "m.zorn", "c", &base.ir_hash).unwrap());
        assert!(verify(&derived).merged.is_some());
    }

    #[test]
    fn payload_enum_scaffold_covers_removed_payload_variant_and_unit_gaining_payload() {
        // Removing a payload variant (nested inside State): only Job gets a migrate block.
        let base = "enum Job { Waiting, Running(u64), Failed(u32) }
            struct State { job: Job }
            cell c { state: State; }
            fn c.init() -> State { return State { job: Job::Running(1u64) }; }
            fn c.step(inout s: State, dt: f64) -> void {}";
        let removed = "enum Job { Waiting, Failed(u32) }
            struct State { job: Job }
            cell c { state: State; }
            fn c.init() -> State { return State { job: Job::Waiting }; }
            fn c.step(inout s: State, dt: f64) -> void {}";
        let (live, ir_hash, derived, scaffold) = scaffold_for(base, removed, "E_MIGRATE_UNDERIVABLE");
        let hash = &live.types["Job"].type_hash;
        assert!(scaffold.contains(&format!("migrate Job#{hash} -> Job (old)")), "{scaffold}");
        assert!(!scaffold.contains("migrate State#"), "{scaffold}");
        assert!(scaffold.contains("match old {"), "{scaffold}");
        assert!(scaffold.contains(&format!("Job#{hash}::Waiting =>")), "{scaffold}");
        assert!(scaffold.contains(&format!("Job#{hash}::Running(x) =>")), "{scaffold}");
        assert!(scaffold.contains(&format!("Job#{hash}::Failed(x) =>")), "{scaffold}");
        let ast = parse_program(&scaffold, "m.zorn").0.unwrap();
        let blocks = parse(fmt_program(&ast).as_bytes(), "m.zorn", "c", &ir_hash).unwrap();
        assert_eq!(blocks.len(), 1);
        let mut incomplete_patch = derived.clone();
        incomplete_patch.kind.items.extend(blocks);
        let incomplete = verify_patch(&live, &[], &[], &incomplete_patch, Platform::base(), &Options::default());
        assert!(incomplete.merged.is_none());
        assert!(incomplete.diagnostics.iter().any(|d| d.code == "E_MISSING_RETURN"), "{:?}", incomplete.diagnostics);

        let completed = scaffold.replace(
            "// Variant Running(u64) was removed; return a Job value.",
            "return Job::Failed(cast<u32>(x));",
        );
        let mut complete_patch = derived;
        complete_patch.kind.items.extend(parse(completed.as_bytes(), "m.zorn", "c", &ir_hash).unwrap());
        assert!(verify_patch(&live, &[], &[], &complete_patch, Platform::base(), &Options::default()).merged.is_some());

        // Turning a unit variant into a payload variant (starting from a payload enum).
        let gained = "enum Job { Waiting(u32), Running(u64), Failed(u32) }
            struct State { job: Job }
            cell c { state: State; }
            fn c.init() -> State { return State { job: Job::Waiting(0u32) }; }
            fn c.step(inout s: State, dt: f64) -> void {}";
        let (live, ir_hash, derived, scaffold) = scaffold_for(base, gained, "E_MIGRATE_UNDERIVABLE");
        let hash = &live.types["Job"].type_hash;
        assert!(scaffold.contains(&format!("Job#{hash}::Waiting =>")), "{scaffold}");
        assert!(scaffold.contains(&format!("Job#{hash}::Running(x) =>")), "{scaffold}");
        assert!(scaffold.contains(&format!("Job#{hash}::Failed(x) =>")), "{scaffold}");
        let ast = parse_program(&scaffold, "m.zorn").0.unwrap();
        let blocks = parse(fmt_program(&ast).as_bytes(), "m.zorn", "c", &ir_hash).unwrap();
        let mut incomplete_patch = derived.clone();
        incomplete_patch.kind.items.extend(blocks);
        let incomplete = verify_patch(&live, &[], &[], &incomplete_patch, Platform::base(), &Options::default());
        assert!(incomplete.diagnostics.iter().any(|d| d.code == "E_MISSING_RETURN"), "{:?}", incomplete.diagnostics);

        let completed = scaffold.replace(
            "// Variant Waiting now carries a u32 payload; return a Job value.",
            "return Job::Waiting(0u32);",
        );
        let mut complete_patch = derived;
        complete_patch.kind.items.extend(parse(completed.as_bytes(), "m.zorn", "c", &ir_hash).unwrap());
        assert!(verify_patch(&live, &[], &[], &complete_patch, Platform::base(), &Options::default()).merged.is_some());

        // Turning a unit variant into a payload variant (starting from a C-like enum).
        let c_enum = "enum Mode { Waiting, Done }
            cell c { state: Mode; }
            fn c.init() -> Mode { return Mode::Waiting; }
            fn c.step(inout s: Mode, dt: f64) -> void {}";
        let c_gained = "enum Mode { Waiting(u32), Done }
            cell c { state: Mode; }
            fn c.init() -> Mode { return Mode::Waiting(0u32); }
            fn c.step(inout s: Mode, dt: f64) -> void {}";
        let (live, ir_hash, derived, scaffold) = scaffold_for(c_enum, c_gained, "E_PATCH_MISSING_MIGRATE");
        let hash = &live.types["Mode"].type_hash;
        assert!(scaffold.contains(&format!("Mode#{hash}::Waiting =>")), "{scaffold}");
        assert!(scaffold.contains(&format!("Mode#{hash}::Done =>")), "{scaffold}");
        let ast = parse_program(&scaffold, "m.zorn").0.unwrap();
        let blocks = parse(fmt_program(&ast).as_bytes(), "m.zorn", "c", &ir_hash).unwrap();
        let mut incomplete_patch = derived.clone();
        incomplete_patch.kind.items.extend(blocks);
        let incomplete = verify_patch(&live, &[], &[], &incomplete_patch, Platform::base(), &Options::default());
        assert!(incomplete.diagnostics.iter().any(|d| d.code == "E_MISSING_RETURN"), "{:?}", incomplete.diagnostics);

        let completed = scaffold.replace(
            "// Variant Waiting now carries a u32 payload; return a Mode value.",
            "return Mode::Waiting(0u32);",
        );
        let mut complete_patch = derived;
        complete_patch.kind.items.extend(parse(completed.as_bytes(), "m.zorn", "c", &ir_hash).unwrap());
        assert!(verify_patch(&live, &[], &[], &complete_patch, Platform::base(), &Options::default()).merged.is_some());
    }

    #[test]
    fn payload_enum_scaffold_handles_owned_payloads_nested_payload_changes_and_struct_target() {
        // Owned payload variant removed: must use `Values(_)` with an Owned comment, never `Values(x)`.
        let base_owned = "enum Store { Empty, Values(Arena<i64>) }
            cell c { state: Store; }
            fn c.init() -> Store { return Store::Empty; }
            fn c.step(inout s: Store, dt: f64) -> void {}";
        let removed_owned = "enum Store { Empty, Sealed(u32) }
            cell c { state: Store; }
            fn c.init() -> Store { return Store::Empty; }
            fn c.step(inout s: Store, dt: f64) -> void {}";
        let (live, ir_hash, derived, scaffold) = scaffold_for(base_owned, removed_owned, "E_PATCH_MISSING_MIGRATE");
        let hash = &live.types["Store"].type_hash;
        assert!(scaffold.contains(&format!("Store#{hash}::Values(_) =>")), "{scaffold}");
        assert!(!scaffold.contains(&format!("Store#{hash}::Values(x)")), "{scaffold}");
        assert!(scaffold.contains("Owned") && scaffold.contains("derived conversion") && scaffold.contains("§10.6.3"), "{scaffold}");
        let ast = parse_program(&scaffold, "m.zorn").0.unwrap();
        let blocks = parse(fmt_program(&ast).as_bytes(), "m.zorn", "c", &ir_hash).unwrap();
        let mut incomplete_patch = derived.clone();
        incomplete_patch.kind.items.extend(blocks);
        let incomplete = verify_patch(&live, &[], &[], &incomplete_patch, Platform::base(), &Options::default());
        assert!(incomplete.diagnostics.iter().any(|d| d.code == "E_MISSING_RETURN"), "{:?}", incomplete.diagnostics);
        assert!(!incomplete.diagnostics.iter().any(|d| d.code == "E_PARTIAL_MOVE"), "{:?}", incomplete.diagnostics);

        let completed = scaffold.replace(
            "// Payload Arena<i64> is Owned and cannot be bound here (E_PARTIAL_MOVE); preserving owned payloads requires a derived conversion (DESIGN.md §10.6.3), or return a Store value.",
            "return Store::Sealed(0u32);",
        );
        let mut complete_patch = derived;
        complete_patch.kind.items.extend(parse(completed.as_bytes(), "m.zorn", "c", &ir_hash).unwrap());
        assert!(verify_patch(&live, &[], &[], &complete_patch, Platform::base(), &Options::default()).merged.is_some());

        // Unit variant gains payload while another variant carries an Owned payload.
        let widened_owned = "enum Store { Empty(u32), Values(Arena<i64>) }
            cell c { state: Store; }
            fn c.init() -> Store { return Store::Empty(0u32); }
            fn c.step(inout s: Store, dt: f64) -> void {}";
        let (live, ir_hash, derived, scaffold) = scaffold_for(base_owned, widened_owned, "E_PATCH_MISSING_MIGRATE");
        let hash = &live.types["Store"].type_hash;
        assert!(scaffold.contains(&format!("Store#{hash}::Empty =>")), "{scaffold}");
        assert!(scaffold.contains(&format!("Store#{hash}::Values(_) =>")), "{scaffold}");
        assert!(scaffold.contains("Owned") && scaffold.contains("derived conversion"), "{scaffold}");
        let ast = parse_program(&scaffold, "m.zorn").0.unwrap();
        let blocks = parse(fmt_program(&ast).as_bytes(), "m.zorn", "c", &ir_hash).unwrap();
        let mut incomplete_patch = derived;
        incomplete_patch.kind.items.extend(blocks);
        let incomplete = verify_patch(&live, &[], &[], &incomplete_patch, Platform::base(), &Options::default());
        assert!(incomplete.diagnostics.iter().any(|d| d.code == "E_MISSING_RETURN"), "{:?}", incomplete.diagnostics);
        assert!(!incomplete.diagnostics.iter().any(|d| d.code == "E_PARTIAL_MOVE"), "{:?}", incomplete.diagnostics);

        // Nested payload struct gains a field (Copy and Owned): only the payload struct gets a migrate block.
        for (base_nested, edited_nested, leaf, enum_name, field_init) in [
            (
                "struct Task { id: u64 }
                 enum Job { Waiting, Running(Task) }
                 struct State { job: Job }
                 cell c { state: State; }
                 fn c.init() -> State { return State { job: Job::Waiting }; }
                 fn c.step(inout s: State, dt: f64) -> void {}",
                "struct Task { id: u64, retries: u32 }
                 enum Job { Waiting, Running(Task) }
                 struct State { job: Job }
                 cell c { state: State; }
                 fn c.init() -> State { return State { job: Job::Waiting }; }
                 fn c.step(inout s: State, dt: f64) -> void {}",
                "Task", "Job", "retries: 0u32,",
            ),
            (
                "struct Bucket { data: Arena<i64>, v: u32 }
                 enum Store { Empty, Values(Bucket) }
                 struct State { store: Store }
                 cell c { state: State; }
                 fn c.init() -> State { return State { store: Store::Empty }; }
                 fn c.step(inout s: State, dt: f64) -> void {}",
                "struct Bucket { data: Arena<i64>, v: u32, w: u32 }
                 enum Store { Empty, Values(Bucket) }
                 struct State { store: Store }
                 cell c { state: State; }
                 fn c.init() -> State { return State { store: Store::Empty }; }
                 fn c.step(inout s: State, dt: f64) -> void {}",
                "Bucket", "Store", "w: 0u32,",
            ),
        ] {
            let (live, ir_hash, derived, scaffold) = scaffold_for(base_nested, edited_nested, "E_MIGRATE_UNDERIVABLE");
            assert!(scaffold.contains(&format!("migrate {leaf}#")), "{scaffold}");
            assert!(!scaffold.contains(&format!("migrate {enum_name}#")), "{scaffold}");
            assert!(!scaffold.contains("migrate State#"), "{scaffold}");
            let completed = scaffold.replace(&format!("return {leaf} {{"), &format!("return {leaf} {{ {field_init}"));
            let mut complete_patch = derived;
            complete_patch.kind.items.extend(parse(completed.as_bytes(), "m.zorn", "c", &ir_hash).unwrap());
            let verified = verify_patch(&live, &[], &[], &complete_patch, Platform::base(), &Options::default());
            assert!(verified.merged.is_some(), "{:?}", verified.diagnostics);
            assert!(verified.plan.unwrap().plan.iter().any(|step| step.from_type == enum_name && step.kind == MigrationKind::DerivedEnum));
        }

        // payload_enum -> struct: variant payloads in `from.fields` must not be emitted as `old.<Variant>`.
        let from_enum = "enum Job { Running(u64), Waiting }
            struct State { item: Job }
            cell c { state: State; }
            fn c.init() -> State { return State { item: Job::Waiting }; }
            fn c.step(inout s: State, dt: f64) -> void {}";
        let to_struct = "struct NewJob { Running: u64 }
            struct State { item: NewJob }
            cell c { state: State; }
            fn c.init() -> State { return State { item: NewJob { Running: 0u64 } }; }
            fn c.step(inout s: State, dt: f64) -> void {}";
        let (_, _, _, scaffold) = scaffold_for(from_enum, to_struct, "E_MIGRATE_UNDERIVABLE");
        assert!(scaffold.contains("migrate Job#") && scaffold.contains("-> NewJob (old)"), "{scaffold}");
        assert!(!scaffold.contains("old.Running"), "{scaffold}");
    }
}
