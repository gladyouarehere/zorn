//! Verify against the exact generation the client read. Nothing mutates the base IR.
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Instant;

use zorn_ir::{BaseIr, FinalIr, FinalizeReport, Lineage, Manifest, ProgramIr, finalize, finalize_reusing, lower, qname};
use zorn_syntax::{CellMemberKind, Diagnostic, FileKind, ItemKind, Node, Patch, PatchItem, PatchItemKind,
    Removal, diag::{Fix, Severity}};
use serde::Serialize;
use serde_json::json;

use crate::{CheckBase, CheckReport, CheckedMigrate, Certificates, MigrationPlan, Options, Platform, check_program,
    check_program_reusing, error, migrate};

#[derive(Default)]
pub struct PatchOutcome {
    pub merged: Option<FinalIr>,
    pub plan: Option<MigrationPlan>,
    pub migrations: Vec<CheckedMigrate>,
    pub diagnostics: Vec<Diagnostic>,
    /// Work counts and phase times of a verification that reused base work.
    pub reuse: ReuseReport,
    /// With reuse, for a verified candidate: what a trusted cache needs to reuse it as a base.
    pub certified: Option<Certified>,
}

/// The expression slots and unit certificates of a verified candidate program.
pub struct Certified {
    pub slots: Vec<Option<String>>,
    pub certificates: Certificates,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ReuseReport {
    pub check: CheckReport,
    pub finalize: FinalizeReport,
    /// Wall time of each phase in milliseconds.
    pub phases_ms: BTreeMap<&'static str, f64>,
}

/// The exact verified base of a patch: the live program, its canonical `ir.json` (whose SHA-256
/// is `ir_hash`), source and manifest, and the certificates recorded when this toolchain
/// verified it. The caller binds all of them to the same `ir_hash`.
pub struct PatchBase<'a> {
    pub ir: &'a ProgramIr,
    pub ir_hash: &'a str,
    pub ir_json: &'a [u8],
    pub source: &'a str,
    pub manifest: &'a Manifest,
    pub certificates: Option<&'a Certificates>,
}

/// The `Patch` wrapper retains the source positions of the declaration and its base anchor.
pub fn verify_patch(live: &ProgramIr, granted_caps: &[String], extra_grants: &[String],
    patch: &Patch, platform: &Platform, options: &Options) -> PatchOutcome
{
    let base = match finalize(live, None) {
        Ok(base) => base,
        Err(e) => {
            let mut out = PatchOutcome::default();
            out.diagnostics.push(error("E_INTERNAL", &patch.span, e, json!({})));
            return out;
        }
    };
    let base = PatchBase { ir: live, ir_hash: &base.ir_hash, ir_json: &base.ir_json, source: &base.source,
        manifest: &base.manifest, certificates: None };
    verify_patch_with(&base, false, granted_caps, extra_grants, patch, platform, options)
}

/// `verify_patch` against an already finalized base. With `reuse`, unit checks and finalization
/// reuse verified base work (DESIGN.md §5.6, A90); the outcome is identical either way, and
/// every gate (cell, exact base, merge, full verification, capabilities, migration, hooks) runs.
pub fn verify_patch_with(base: &PatchBase, reuse: bool, granted_caps: &[String], extra_grants: &[String],
    patch: &Patch, platform: &Platform, options: &Options) -> PatchOutcome
{
    let mut out = PatchOutcome::default();
    let mut clock = Instant::now();
    let mut lap = |name: &'static str, phases: &mut BTreeMap<&'static str, f64>| {
        phases.insert(name, clock.elapsed().as_secs_f64() * 1e3);
        clock = Instant::now();
    };
    let internal = |message| error("E_INTERNAL", &patch.span, message, json!({}));
    let live = base.ir;
    // Splicing copies bytes of the base `ir.json`: it must be the exact base.
    if reuse && zorn_ir::digest_bytes(base.ir_json) != base.ir_hash {
        out.diagnostics.push(internal("The verified base does not match its ir_hash".into()));
        return out;
    }
    let decl = &patch.kind;
    if zorn_ir::is_run_once(&live.ast) {
        out.diagnostics.push(crate::diff::run_once_patch(patch.diagnostic_span(), Some(&decl.name)));
        return out;
    }
    if decl.name != base.manifest.cell_name {
        out.diagnostics.push(error("E_PATCH_CELL_MISMATCH", patch.diagnostic_span(), "Patch names a different cell",
            json!({"expected":base.manifest.cell_name, "actual":decl.name})));
        return out;
    }
    if !base.ir_hash.starts_with(&decl.base) {
        let token = patch.part(0);
        let mut d = error("E_PATCH_STALE_BASE", token.unwrap_or(&patch.span), "The running program no longer matches the patch base",
            json!({"expected":base.ir_hash, "actual":decl.base}));
        if let Some(span) = token {
            d.fixes.push(Fix { span: span.clone(), replacement: format!("#{}", base.ir_hash),
                description: "Re-read the live source before updating the base hash".into() });
        }
        out.diagnostics.push(d);
        return out;
    }

    // Reparse the canonical base, not its author's original file: inherited spans and
    // fixes must address the same bytes another client can fetch from `source`.
    let label = format!("<live:{}@{}>", decl.name, &base.ir_hash[..8]);
    let (Some(mut ast), _) = zorn_syntax::parse_program(&base.source, &label) else {
        out.diagnostics.push(internal("Cannot parse the live program's canonical source".into()));
        return out;
    };
    let FileKind::Program(items) = &mut ast.kind else { unreachable!("finalize requires a program") };
    merge(items, &decl.items, &mut out.diagnostics);
    if has_errors(&out.diagnostics) { return out; }
    lap("merge", &mut out.reuse.phases_ms);
    let (mut ir, mut ds) = lower(ast);
    lap("lower", &mut out.reuse.phases_ms);
    let mut certificates = None;
    if !has_errors(&ds) {
        if reuse {
            let check_base = base.certificates.map(|certificates| CheckBase { ir: live, certificates });
            let (checked, certified, report) = check_program_reusing(&mut ir, platform, options, check_base.as_ref());
            ds.extend(checked);
            out.reuse.check = report;
            certificates = Some(certified);
        } else {
            ds.extend(check_program(&mut ir, platform, options));
        }
    }
    lap("check", &mut out.reuse.phases_ms);
    for d in &mut ds {
        if d.code == "E_HOOK_SIG" { d.code = "E_PATCH_BAD_HOOK_SIG"; }
        if d.span.file.as_ref() == label.as_str() {
            d.details["inherited"] = true.into();
            d.message.push_str(" (inherited from the running program)");
        }
    }
    out.diagnostics = ds;
    if has_errors(&out.diagnostics) { return out; }
    let lineage = Lineage { base_ir_hash: base.ir_hash.to_string(), migration: None };
    let finalized = if reuse {
        let base_ir = BaseIr { ir: live, ir_json: base.ir_json, manifest: base.manifest };
        finalize_reusing(&ir, Some(&lineage), Some(&base_ir))
    } else {
        finalize(&ir, Some(&lineage)).map(|f| (f, FinalizeReport::default()))
    };
    let mut merged = match finalized {
        Ok((result, report)) => { out.reuse.finalize = report; result }
        Err(e) => { out.diagnostics.push(internal(e)); return out; }
    };
    lap("finalize", &mut out.reuse.phases_ms);
    let blocks: Vec<_> = decl.items.iter().filter(|p| matches!(p.kind, PatchItemKind::Migrate { .. })).collect();
    if blocks.is_empty() && merged.ir_hash == lineage.base_ir_hash {
        out.diagnostics.push(error("E_PATCH_NOOP", &patch.span, "Patch leaves the program unchanged",
            json!({"ir_hash":merged.ir_hash})));
    }
    let missing: BTreeSet<_> = merged.manifest.caps.iter()
        .filter(|cap| !granted_caps.contains(cap) && !extra_grants.contains(cap)).collect();
    if !missing.is_empty() {
        let span = decl.items.iter().rev().find(|p| matches!(p.kind, PatchItemKind::Member(CellMemberKind::Caps(_))))
            .map_or(&patch.span, |p| &p.span);
        out.diagnostics.push(error("E_PATCH_CAP_ESCALATION", span, "Patch requests capabilities not granted by the process or request",
            json!({"missing":missing})));
    }
    if !has_errors(&out.diagnostics) {
        let (plan, bodies, ds) = migrate::plan(live, &ir, &base.manifest.state_type, &merged.manifest.state_type,
            &blocks, options, &patch.span);
        out.diagnostics.extend(ds);
        if !has_errors(&out.diagnostics) {
            merged.manifest.migration = plan.clone();
            out.merged = Some(merged);
            out.plan = plan;
            out.migrations = bodies;
            out.certified = certificates.map(|certificates| Certified { slots: ir.expression_types.clone(), certificates });
        }
    }
    lap("capabilities_migration", &mut out.reuse.phases_ms);
    out.diagnostics.sort_by(|a, b| (&a.span.file, a.span.start).cmp(&(&b.span.file, b.span.start)));
    out
}

fn has_errors(diagnostics: &[Diagnostic]) -> bool { diagnostics.iter().any(|d| d.severity == Severity::Error) }

fn located<T>(item: &PatchItem, kind: T) -> Node<T> {
    Node { kind, span: item.span.clone(), focus: item.focus.clone(), parts: item.parts.clone(),
        cap_locations: item.cap_locations.clone(), trivia: item.trivia.clone() }
}

fn name(kind: &ItemKind) -> Option<String> {
    Some(match kind {
        ItemKind::Struct(s) => s.name.clone(), ItemKind::Enum(e) => e.name.clone(),
        ItemKind::Function(f) => qname(&f.signature.name), ItemKind::Extern(e) => qname(&e.signature.name),
        ItemKind::Cell { .. } | ItemKind::Main(_) | ItemKind::Import(_) => return None,
    })
}

fn merge(items: &mut Vec<zorn_syntax::Item>, edits: &[PatchItem], diagnostics: &mut Vec<Diagnostic>) {
    let members = items.iter_mut().find_map(|i| match &mut i.kind {
        ItemKind::Cell { members, .. } => Some(members), _ => None,
    }).expect("a finalized live program has a cell");
    merge_members(members, edits, diagnostics);
    let mut index: HashMap<_, _> = items.iter().enumerate().filter_map(|(i, item)| Some((name(&item.kind)?, i))).collect();
    let mut removed = BTreeSet::new();
    for edit in edits {
        use PatchItemKind as P;
        let kind = match &edit.kind {
            P::Struct(s) => ItemKind::Struct(s.clone()), P::Enum(e) => ItemKind::Enum(e.clone()),
            P::Function(f) => ItemKind::Function(f.clone()), P::Extern(e) => ItemKind::Extern(e.clone()),
            P::Member(_) | P::Migrate { .. } | P::Remove(Removal::Invariants) => continue,
            P::Remove(r) => {
                let key = match r {
                    Removal::Function(q) => qname(q), Removal::Struct(s) | Removal::Enum(s) | Removal::Extern(s) => s.clone(),
                    Removal::Invariants => unreachable!(),
                };
                if let Some(&i) = index.get(&key) && matches!((r, &items[i].kind),
                    (Removal::Function(_), ItemKind::Function(_)) | (Removal::Struct(_), ItemKind::Struct(_)) |
                    (Removal::Enum(_), ItemKind::Enum(_)) | (Removal::Extern(_), ItemKind::Extern(_))) {
                    index.remove(&key);
                    removed.insert(i);
                } else {
                    diagnostics.push(error("E_PATCH_REMOVE_UNKNOWN", &edit.span, format!("No matching definition of {key} to remove"),
                        json!({"name":key})));
                }
                continue;
            }
        };
        let key = name(&kind).expect("patch definition");
        let item = located(edit, kind);
        match index.entry(key) {
            std::collections::hash_map::Entry::Occupied(e) => items[*e.get()] = item,
            std::collections::hash_map::Entry::Vacant(e) => { e.insert(items.len()); items.push(item); }
        }
    }
    if !removed.is_empty() {
        let mut i = 0;
        items.retain(|_| { i += 1; !removed.contains(&(i - 1)) });
    }
}

fn merge_members(members: &mut Vec<zorn_syntax::CellMember>, edits: &[PatchItem], diagnostics: &mut Vec<Diagnostic>) {
    use CellMemberKind as C;
    let mut next_invariant = 0;
    let mut clear = false;
    for edit in edits {
        let conflict = || error("E_PATCH_INVARIANT_LIST", &edit.span,
            "A single clear cannot accompany another clear or an invariant", json!({}));
        let member = match &edit.kind {
            PatchItemKind::Remove(Removal::Invariants) => {
                if clear || next_invariant != 0 { diagnostics.push(conflict()); }
                clear = true;
                continue;
            }
            PatchItemKind::Member(m) => m,
            _ => continue,
        };
        let slot = match member {
            C::Invariant(_) => {
                if clear { diagnostics.push(conflict()); continue; }
                let slot = members.iter().enumerate().skip(next_invariant).find(|(_, m)| matches!(m.kind, C::Invariant(_)))
                    .map(|(i, _)| i);
                next_invariant = slot.unwrap_or(members.len()) + 1;
                slot
            }
            C::State(_) => members.iter().position(|m| matches!(m.kind, C::State(_))),
            C::Caps(_) => members.iter().rposition(|m| matches!(m.kind, C::Caps(_))),
        };
        let node = located(edit, member.clone());
        if let Some(slot) = slot { members[slot] = node; } else { members.push(node); }
    }
    if clear || next_invariant != 0 {
        members.extract_if(next_invariant.., |m| matches!(m.kind, C::Invariant(_))).for_each(drop);
    }
}
