use std::{cell::{Cell, RefCell}, collections::BTreeMap};

use zorn_ir::{DropPlan, MigrateFn, ProgramIr, TypeTable, visit_block_exprs};
use zorn_syntax::{Diagnostic, PatchItem, PatchItemKind, diag::Severity};
use serde_json::Value;

use crate::{Effects, MigrateContext, Options, Purity, Scope, check_body_with, error, types::Ty};

pub(super) use zorn_ir::lower_migrate as lower;

/// The verified implementation of a user conversion, kept outside canonical program IR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedMigrate {
    pub plan_index: usize,
    pub body: CheckedBody,
}

/// Everything needed to lower a user migration together with the old and new programs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedBody {
    pub decl: PatchItem,
    /// A canonical type spelling per expression in `zorn_ir::visit_block_exprs` preorder.
    /// Base-program named types carry their full `#hash`, including inside composites.
    pub expression_types: Vec<String>,
    /// Full old identities for qualified mentions, including match patterns and local types.
    pub old_types: BTreeMap<String, String>,
    /// Expression slot to plan index for each `migrate(in …)`.
    pub conversions: BTreeMap<usize, usize>,
    /// Struct literal slot to the fields filled by its spread and their plan indices.
    /// Source and target field names are the same; fields are in target declaration order.
    pub field_conversions: BTreeMap<usize, Vec<(String, usize)>>,
    pub drops: DropPlan,
    /// Additional layouts inferred by the body, keyed by their checked type spelling.
    /// Qualified keys use base layouts; their internal names and edges retain base spellings.
    pub new_types: TypeTable,
}

pub(super) fn check(
    old: &ProgramIr,
    new: &ProgramIr,
    migration: MigrateFn,
    options: &Options,
    derive: impl FnMut(&Ty, &Ty) -> Result<usize, Value>,
) -> (Option<CheckedBody>, Vec<Diagnostic>) {
    let MigrateFn { mut decl, old_types, .. } = migration;
    let visibility = crate::modules::check_migration_visibility(old, new, &mut decl);
    if !visibility.is_empty() { return (None, visibility); }
    let PatchItemKind::Migrate { old: from, new: to, binding, body } = &decl.kind else { unreachable!() };
    let scope = Scope {
        bindings: Vec::new(),
        migrate: Some(MigrateContext { old, binding: binding.clone(), from: from.name.clone(), converts: &|_, _| unreachable!() }),
        effects: Effects::Pure(Purity::Migrate),
    };
    let derive = RefCell::new(derive);
    let failed = Cell::new(false);
    let conversions = RefCell::new(BTreeMap::new());
    let field_conversions = RefCell::<BTreeMap<_, Vec<_>>>::new(BTreeMap::new());
    let record = |slot, field: Option<&str>, from: &Ty, to: &Ty| {
        let plan_index = derive.borrow_mut()(from, to).inspect_err(|_| failed.set(true))?;
        if let Some(field) = field {
            field_conversions.borrow_mut().entry(slot).or_default().push((field.into(), plan_index));
        } else {
            conversions.borrow_mut().insert(slot, plan_index);
        }
        Ok(())
    };
    let name = format!("migrate {} -> {to}", from.name);
    let checked = check_body_with(new, &name, &[], Some(to), body, &scope, Some(&record));
    let mut diagnostics = checked.diagnostics;
    if !options.warnings { diagnostics.retain(|d| d.severity == Severity::Error); }
    if failed.get() || diagnostics.iter().any(|d| d.severity == Severity::Error) {
        return (None, diagnostics);
    }
    let expression_types = checked.expression_types.into_iter().enumerate()
        .map(|(slot, ty)| ty.ok_or(slot)).collect::<Result<Vec<_>, _>>();
    let expression_types = match expression_types {
        Ok(types) => types,
        Err(untyped) => {
            let mut slot = 0;
            visit_block_exprs(body, |e| {
                if slot == untyped {
                    diagnostics.push(error("E_TYPE_ANNOTATION_NEEDED", &e.span, "Cannot determine the type of this expression", Value::Null));
                }
                slot += 1;
            });
            diagnostics.sort_by_key(|d| d.span.start);
            return (None, diagnostics);
        }
    };
    (Some(CheckedBody {
        decl, old_types, expression_types,
        conversions: conversions.into_inner(),
        field_conversions: field_conversions.into_inner(),
        drops: checked.drops,
        new_types: checked.new_types,
    }), diagnostics)
}
