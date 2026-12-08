mod body;

pub use body::{CheckedBody, CheckedMigrate};
pub type MigrationPlan = zorn_ir::Migration;

use std::{borrow::Cow, collections::{BTreeMap, BTreeSet}};

use zorn_ir::{MigrateFn, MigrationKind, MigrationStep, ProgramIr, TypeLayout, TypeTable, intern_type};
use zorn_syntax::{Diagnostic, PatchItem, PatchItemKind, Span, diag::Severity};
use serde_json::{Value, json};

use crate::{Options, error, types::{Ty, parse_type}};

pub(crate) fn plan(
    old: &ProgramIr, new: &ProgramIr, from: &str, to: &str,
    decls: &[&PatchItem], options: &Options, span: &Span,
) -> (Option<MigrationPlan>, Vec<CheckedMigrate>, Vec<Diagnostic>) {
    let (a, b) = (&old.types[from], &new.types[to]);
    if decls.is_empty() && a.type_hash == b.type_hash {
        return (None, Vec::new(), Vec::new());
    }

    let mut diagnostics = Vec::new();
    let mut users = Users::new();
    let mut pairs = Vec::new();
    for &decl in decls {
        let PatchItemKind::Migrate { old: source, new: target, .. } = &decl.kind else { continue };
        let (migration, diags) = body::lower(decl, new, old);
        diagnostics.extend(diags);
        let Some(migration) = migration else { continue };
        let targets = users.entry(source.name.as_str()).or_default();
        if targets.contains_key(target.as_str()) {
            diagnostics.push(error("E_MIGRATE_DUPLICATE", decl.diagnostic_span(),
                format!("Duplicate migration from {} to {target}", source.name), pair_details(&source.name, target)));
        } else {
            targets.insert(target, migration);
            pairs.push((source.name.as_str(), target.as_str(), decl.diagnostic_span()));
        }
    }
    if !diagnostics.is_empty() {
        return (None, Vec::new(), diagnostics);
    }

    let mut planner = Planner {
        old, new, options, ancestors: repair_ancestors(&old.types, &users), users: &users,
        old_extra: None, new_extra: None, visits: BTreeMap::new(), retargeting: 0, steps: Vec::new(),
        checked: Vec::new(), diagnostics,
    };
    if let Err(Failure::Shape { details, nested }) = planner.derive(from, to) {
        let code = if nested { "E_MIGRATE_UNDERIVABLE" } else { "E_PATCH_MISSING_MIGRATE" };
        planner.diagnostics.push(error(code, span, failure_message(&details), details));
    }
    let (steps, checked) = (planner.steps.len(), planner.checked.len());

    // Validate declarations even if they are not needed by the running state's conversion.
    let reachable = options.warnings.then(|| contained_types(&old.types, from));
    for (source, target, span) in pairs {
        if reachable.as_ref().is_some_and(|r| !r.contains(source)) {
            let mut diagnostic = error("W_MIGRATE_UNUSED", span,
                format!("Migration from {source} to {target} has no source value in the old state"), pair_details(source, target));
            diagnostic.severity = Severity::Warning;
            planner.diagnostics.push(diagnostic);
        }
        let _ = planner.derive(source, target);
    }
    if planner.diagnostics.iter().any(|d| d.severity == Severity::Error) {
        return (None, Vec::new(), planner.diagnostics);
    }
    planner.steps.truncate(steps);
    planner.checked.truncate(checked);
    (Some(MigrationPlan { from_state_hash: a.type_hash.clone(), to_state_hash: b.type_hash.clone(), plan: planner.steps }),
        planner.checked, planner.diagnostics)
}

type Users<'a> = BTreeMap<&'a str, BTreeMap<&'a str, MigrateFn>>;

#[derive(Clone)]
enum Failure {
    Shape { details: Value, nested: bool },
    Reported,
}

impl Failure {
    fn retry_details(self) -> Value {
        match self {
            Self::Shape { details, .. } => details,
            Self::Reported => Value::Null,
        }
    }

    fn nested(self) -> Self {
        match self {
            Self::Shape { details, .. } => Self::Shape { details, nested: true },
            Self::Reported => Self::Reported,
        }
    }
}

type Conversion = Result<usize, Failure>;

/// The placeholder index of a conversion that is still being derived (see `Planner::retarget`).
const PENDING: usize = usize::MAX;

// A visiting pair has no result yet; a request for it would produce a recursive migration.
struct Planner<'a> {
    old: &'a ProgramIr,
    new: &'a ProgramIr,
    options: &'a Options,
    users: &'a Users<'a>,
    ancestors: BTreeSet<&'a str>,
    old_extra: Option<TypeTable>,
    new_extra: Option<TypeTable>,
    visits: BTreeMap<String, BTreeMap<String, Option<Conversion>>>,
    /// Nesting depth of handle retargets whose element conversion is being derived (see `retarget`).
    retargeting: usize,
    steps: Vec<MigrationStep>,
    checked: Vec<CheckedMigrate>,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> Planner<'a> {
    fn derive(&mut self, from: &str, to: &str) -> Conversion {
        if let Some(result) = self.visits.get(from).and_then(|targets| targets.get(to)) {
            return result.clone().unwrap_or_else(|| {
                // Below a retarget, a visiting pair is a handle inside its own element: the
                // structural parents that receive this placeholder only test for success.
                if self.retargeting > 0 { return Ok(PENDING); }
                let mut details = pair_details(from, to);
                details["reason"] = json!("cycle");
                Err(Failure::Shape { details, nested: true })
            });
        }
        self.visits.entry(from.into()).or_default().insert(to.into(), None);
        let result = self.build(from, to);
        *self.visits.get_mut(from).unwrap().get_mut(to).unwrap() = Some(result.clone());
        result
    }

    fn build(&mut self, from: &str, to: &str) -> Conversion {
        use MigrationKind::*;

        let a = layout(&self.old.types, &self.old_extra, from).unwrap();
        let b = layout(&self.new.types, &self.new_extra, to).unwrap();
        let mut checked = None;
        let kind = if let Some(user) = self.users.get(from).and_then(|targets| targets.get(to)) {
            // A body records the plan index of every conversion it requests, so a visiting pair
            // is a recursive migration there even below a retarget.
            let retargeting = std::mem::take(&mut self.retargeting);
            let (body, diagnostics) = body::check(self.old, self.new, user.clone(), self.options,
                |from, to| self.request(from, to));
            self.retargeting = retargeting;
            self.diagnostics.extend(diagnostics);
            checked = Some(body.ok_or(Failure::Reported)?);
            User
        } else if a.type_hash == b.type_hash && !self.has_repair_inside(&a) {
            Identity
        } else {
            let mismatch = || Failure::Shape { details: pair_details(from, to), nested: false };
            match (a.kind.as_str(), b.kind.as_str()) {
                ("array", "array") if a.count == b.count => {
                    self.derive(elem(&a), elem(&b)).map_err(Failure::nested)?;
                    Array
                }
                ("option", "option") => {
                    self.derive(elem(&a), elem(&b)).map_err(Failure::nested)?;
                    Option
                }
                ("arena", "arena") => {
                    self.derive(elem(&a), elem(&b)).map_err(Failure::nested)?;
                    Arena
                }
                ("seq", "seq") => {
                    self.derive(elem(&a), elem(&b)).map_err(Failure::nested)?;
                    Seq
                }
                ("handle", "handle") => {
                    self.retarget(elem(&a), elem(&b)).map_err(|cause| match cause {
                        Failure::Reported => Failure::Reported,
                        Failure::Shape { details: cause, .. } => {
                            let mut details = pair_details(from, to);
                            if !cause.is_null() { details["causes"] = json!([cause]); }
                            Failure::Shape { details, nested: false }
                        }
                    })?;
                    Handle
                }
                ("enum", "enum") if from == to => {
                    let missing: Vec<_> = a.variants.iter().filter(|v| !b.variants.contains(v)).collect();
                    if !missing.is_empty() {
                        let mut details = pair_details(from, to);
                        details["missing_variants"] = json!(missing);
                        details["variants"] = json!(missing);
                        return Err(Failure::Shape { details, nested: false });
                    }
                    DerivedEnum
                }
                ("enum" | "payload_enum", "enum" | "payload_enum") if from == to => {
                    self.variants(&a, &b)?;
                    DerivedEnum
                }
                ("struct", "struct") => {
                    self.fields(&a, &b)?;
                    DerivedStruct
                }
                _ => return Err(mismatch()),
            }
        };
        let index = self.steps.len();
        self.steps.push(MigrationStep { from_type: from.into(), from: a.type_hash.clone(),
            to_type: to.into(), to: b.type_hash.clone(), kind });
        if let Some(body) = checked {
            self.checked.push(CheckedMigrate { plan_index: index, body });
        }
        Ok(index)
    }

    fn fields(&mut self, a: &TypeLayout, b: &TypeLayout) -> Result<(), Failure> {
        let old: BTreeMap<_, _> = a.fields.iter().map(|f| (f.name.as_str(), f.ty.as_str())).collect();
        let new: BTreeMap<_, _> = b.fields.iter().map(|f| (f.name.as_str(), f.ty.as_str())).collect();
        let mut retyped = Vec::new();
        if a.name != b.name || old.keys().ne(new.keys()) {
            let added: Vec<_> = new.keys().filter(|f| !old.contains_key(*f)).collect();
            let removed: Vec<_> = old.keys().filter(|f| !new.contains_key(*f)).collect();
            for field in &b.fields {
                if let Some(&from) = old.get(field.name.as_str()).filter(|&&from| from != field.ty) {
                    retyped.push(field_change(&field.name, from, &field.ty));
                }
            }
            let mut details = pair_details(&a.name, &b.name);
            details["added_fields"] = json!(added);
            details["removed_fields"] = json!(removed);
            details["retyped_fields"] = json!(retyped);
            return Err(Failure::Shape { details, nested: false });
        }

        let mut causes = BTreeMap::new();
        let mut reported = false;
        for field in &b.fields {
            let from = old[field.name.as_str()];
            match self.derive(from, &field.ty) {
                Ok(_) => {}
                Err(Failure::Reported) => reported = true,
                Err(Failure::Shape { mut details, .. }) => {
                    retyped.push(field_change(&field.name, from, &field.ty));
                    // Report reused failures once even when many fields share the same type.
                    if let Some(Value::Array(nested)) = details.as_object_mut().unwrap().remove("causes") {
                        for cause in nested {
                            insert_cause(&mut causes, cause);
                        }
                    }
                    insert_cause(&mut causes, details);
                }
            }
        }
        if !causes.is_empty() {
            let mut details = pair_details(&a.name, &b.name);
            details["retyped_fields"] = json!(retyped);
            let missing: BTreeSet<_> = causes.values().filter_map(|cause| cause["missing_variants"].as_array())
                .flatten().filter_map(Value::as_str).collect();
            if !missing.is_empty() {
                details["missing_variants"] = json!(missing);
            }
            let variants: BTreeSet<_> = causes.values().filter_map(|cause| cause["variants"].as_array())
                .flatten().filter_map(Value::as_str).collect();
            if !variants.is_empty() {
                details["variants"] = json!(variants);
            }
            details["causes"] = json!(causes.into_values().collect::<Vec<_>>());
            return Err(Failure::Shape { details, nested: true });
        }
        if reported { Err(Failure::Reported) } else { Ok(()) }
    }

    /// Rule 4 for payload enums (§10.6.3): variants map by name, a unit variant to a unit variant and
    /// a payload `P` to a payload `Q` with a derivable `M(P, Q)`. `details.variants` lists every old
    /// variant that cannot be mapped; a failure caused only by payload conversions is nested.
    fn variants(&mut self, a: &TypeLayout, b: &TypeLayout) -> Result<(), Failure> {
        let payload = |t: &TypeLayout, v: &str| t.fields.iter().find(|f| f.name == v).map(|f| f.ty.clone());
        let (mut unmappable, mut missing, mut causes) = (Vec::new(), Vec::new(), BTreeMap::new());
        let (mut reported, mut direct) = (false, false);
        for v in &a.variants {
            if !b.variants.contains(v) {
                missing.push(v.as_str());
                unmappable.push(v.as_str());
                direct = true;
                continue;
            }
            match (payload(a, v), payload(b, v)) {
                (None, None) => {}
                (Some(from), Some(to)) => match self.derive(&from, &to) {
                    Ok(_) => {}
                    Err(Failure::Reported) => reported = true,
                    Err(Failure::Shape { mut details, .. }) => {
                        unmappable.push(v.as_str());
                        if let Some(Value::Array(nested)) = details.as_object_mut().unwrap().remove("causes") {
                            for cause in nested { insert_cause(&mut causes, cause); }
                        }
                        insert_cause(&mut causes, details);
                    }
                },
                _ => {
                    unmappable.push(v.as_str());
                    direct = true;
                }
            }
        }
        if !unmappable.is_empty() {
            let mut details = pair_details(&a.name, &b.name);
            details["variants"] = json!(unmappable);
            if !missing.is_empty() { details["missing_variants"] = json!(missing); }
            if !causes.is_empty() { details["causes"] = json!(causes.into_values().collect::<Vec<_>>()); }
            return Err(Failure::Shape { details, nested: !direct });
        }
        if reported { Err(Failure::Reported) } else { Ok(()) }
    }

    /// Whether `Handle<from>` may be retargeted to `Handle<to>` (§4.9 rule 3): the element names
    /// match, or this patch defines `M(from, to)` by rules 1–5. The handle conversion copies the bits
    /// and never runs the element conversion, so a pair that is still being derived when the element
    /// conversion reaches it again (a handle inside its own element) counts as defined: if that
    /// pair fails, so does every conversion that holds this handle, and the patch is rejected.
    /// A shape error carries the element's failure details, if there are any.
    fn retarget(&mut self, from: &str, to: &str) -> Result<(), Failure> {
        if from == to || self.users.get(from).is_some_and(|targets| targets.contains_key(to)) {
            return Ok(());
        }
        if !ensure_layout(&self.old.types, &mut self.old_extra, from)
            || !ensure_layout(&self.new.types, &mut self.new_extra, to) {
            return Err(Failure::Shape { details: Value::Null, nested: false });
        }
        self.retargeting += 1;
        let result = self.derive(from, to);
        self.retargeting -= 1;
        result.map(drop)
    }

    fn request(&mut self, from: &Ty, to: &Ty) -> Result<usize, Value> {
        let (a, b) = (from.own_spelling(), to.own_spelling());
        if !compatible_side(from, true, self.old, self.new) || !compatible_side(to, false, self.old, self.new)
            || !ensure_layout(&self.old.types, &mut self.old_extra, &a)
            || !ensure_layout(&self.new.types, &mut self.new_extra, &b) {
            return Err(pair_details(&from.spelling(), &to.spelling()));
        }
        self.derive(&a, &b).map_err(Failure::retry_details)
    }

    fn has_repair_inside(&self, ty: &TypeLayout) -> bool {
        self.ancestors.contains(ty.name.as_str()) || (!self.old.types.contains_key(&ty.name)
            && children(ty).any(|name| self.users.contains_key(name)
                || layout(&self.old.types, &self.old_extra, name).is_some_and(|child| self.has_repair_inside(&child))))
    }
}

fn compatible_side(ty: &Ty, base: bool, old: &ProgramIr, new: &ProgramIr) -> bool {
    match ty {
        Ty::Named { name, old: origin } if base != origin.is_some() => {
            old.types.get(name).zip(new.types.get(name)).is_some_and(|(a, b)| a.type_hash == b.type_hash)
        }
        Ty::Array(t, _) | Ty::Arena(t) | Ty::Seq(t) | Ty::Option(t) | Ty::Handle(t) => compatible_side(t, base, old, new),
        Ty::Str | Ty::Void | Ty::Error => false,
        _ => true,
    }
}

fn layout<'a>(base: &'a TypeTable, extra: &Option<TypeTable>, name: &str) -> Option<Cow<'a, TypeLayout>> {
    base.get(name).map(Cow::Borrowed).or_else(|| extra.as_ref()?.get(name).cloned().map(Cow::Owned))
}

fn ensure_layout(base: &TypeTable, extra: &mut Option<TypeTable>, name: &str) -> bool {
    base.contains_key(name) || extra.as_ref().is_some_and(|t| t.contains_key(name))
        || parse_type(name).is_some_and(|ty| intern_type(extra.get_or_insert_with(|| base.clone()), &ty).is_ok())
}

fn elem(ty: &TypeLayout) -> &str { ty.elem.as_deref().unwrap() }

fn children(ty: &TypeLayout) -> impl Iterator<Item = &str> {
    ty.fields.iter().map(|f| f.ty.as_str()).chain(ty.elem.as_deref().filter(|_| ty.kind != "handle"))
}

fn contained_types<'a>(table: &'a TypeTable, root: &'a str) -> BTreeSet<&'a str> {
    let mut contained = BTreeSet::new();
    let mut pending = vec![root];
    while let Some(name) = pending.pop() {
        if contained.insert(name) {
            pending.extend(children(&table[name]));
        }
    }
    contained
}

// Walk value edges in reverse once, so an unchanged type can only collapse when
// no conversion needs to reach a declared repair below it.
fn repair_ancestors<'a>(table: &'a TypeTable, users: &Users<'a>) -> BTreeSet<&'a str> {
    if users.is_empty() { return BTreeSet::new(); }
    let mut parents: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for (name, ty) in table {
        for child in children(ty) {
            parents.entry(child).or_default().push(name.as_str());
        }
    }
    let mut ancestors = BTreeSet::new();
    let mut pending: Vec<_> = users.keys().copied().collect();
    while let Some(name) = pending.pop() {
        if let Some(names) = parents.get(name) {
            pending.extend(names.iter().copied().filter(|&p| ancestors.insert(p)));
        }
    }
    ancestors
}

fn pair_details(from: &str, to: &str) -> Value { json!({"from_type": from, "to_type": to}) }

fn field_change(field: &str, from: &str, to: &str) -> Value { json!({"field": field, "from": from, "to": to}) }

fn insert_cause(causes: &mut BTreeMap<(String, String), Value>, cause: Value) {
    let key = (cause["from_type"].as_str().unwrap().into(), cause["to_type"].as_str().unwrap().into());
    causes.entry(key).or_insert(cause);
}

fn failure_message(details: &Value) -> String {
    let mut message = format!("No migration derives {} -> {}", details["from_type"].as_str().unwrap(), details["to_type"].as_str().unwrap());
    for (key, label) in [("added_fields", "added fields"), ("removed_fields", "removed fields"),
        ("retyped_fields", "retyped fields"), ("missing_variants", "missing variants"), ("variants", "unmappable variants")] {
        if key == "variants" && details[key] == details["missing_variants"] { continue; }
        if let Some(values) = details[key].as_array().filter(|v| !v.is_empty()) {
            let names: Vec<_> = values.iter().map(|v| v.as_str().or_else(|| v["field"].as_str()).unwrap()).collect();
            message.push_str(&format!("; {label}: {}", names.join(", ")));
        }
    }
    if let Some(causes) = details["causes"].as_array() {
        for cause in causes {
            message.push_str("; ");
            message.push_str(&failure_message(cause));
        }
    } else if details["reason"] == "cycle" {
        message.push_str("; the conversion depends on itself");
    }
    message
}
