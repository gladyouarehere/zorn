use std::collections::{BTreeMap, BTreeSet};

use zorn_ir::{qname, visit_block_exprs, visit_exprs};
use zorn_syntax::{
    CellMemberKind, Diagnostic, Expr, ExprKind, Function, Item, ItemKind, Mode, Node, QName,
    Signature, Span, TypeKind,
    diag::{Fix, Severity},
};
use serde_json::json;

use crate::{Platform, error};

type Effects<'a> = BTreeMap<(&'a str, Option<&'a str>), &'a [String]>;

/// The capability of each effectful built-in (DESIGN.md §§10.6.1, 10.6.5), in `EFFECT_BUILTINS` order.
static BUILTIN_CAPS: std::sync::LazyLock<Vec<[String; 1]>> =
    std::sync::LazyLock::new(|| zorn_ir::EFFECT_BUILTINS.iter().map(|b| [b.cap.to_string()]).collect());

/// The functions and imports whose calls are effects: those that declare a non-empty `caps`,
/// and the effectful built-ins.
fn effect_table(items: &[Item]) -> Effects<'_> {
    let mut effects = Effects::new();
    for (builtin, caps) in zorn_ir::EFFECT_BUILTINS.iter().zip(BUILTIN_CAPS.iter()) {
        effects.insert((builtin.name, None), &caps[..]);
    }
    for item in items {
        let signature = match &item.kind {
            ItemKind::Function(function) => &function.signature,
            ItemKind::Extern(import) => &import.signature,
            _ => continue,
        };
        if let Some(caps) = signature.caps.as_deref().filter(|caps| !caps.is_empty()) {
            effects.entry(key(&signature.name)).or_insert(caps);
        }
    }
    effects
}

pub(crate) fn check(items: &[Item], platform: &Platform, out: &mut Vec<Diagnostic>) {
    let effects = effect_table(items);
    let mut cell = None;
    for item in items {
        let signature = match &item.kind {
            ItemKind::Function(function) => &function.signature,
            ItemKind::Extern(import) => &import.signature,
            ItemKind::Cell { name, members } => {
                let mut state = None;
                let mut ceiling = &[][..];
                for member in members {
                    match &member.kind {
                        CellMemberKind::State(ty) => state = Some(ty.as_str()),
                        CellMemberKind::Caps(caps) => {
                            check_names(member, caps, platform, out);
                            ceiling = caps.as_slice();
                        }
                        CellMemberKind::Invariant(_) => {}
                    }
                }
                cell = Some((name.as_str(), state, ceiling));
                continue;
            }
            _ => continue,
        };
        if let Some(caps) = signature.caps.as_deref().filter(|caps| !caps.is_empty()) {
            check_names(item, caps, platform, out);
        }
    }

    for item in items {
        match &item.kind {
            ItemKind::Function(function) => {
                let sig = &function.signature;
                if let Some((cell_name, state, ceiling)) = cell
                    && let Some(caps) = sig.caps.as_deref()
                    && sig.name.name == cell_name
                    && is_hook_or_entry(sig, state)
                {
                    let excess: BTreeSet<_> = caps.iter().filter(|cap| !ceiling.contains(cap)).collect();
                    if !excess.is_empty() {
                        let function = qname(&sig.name);
                        out.push(error("E_CELL_CAP_EXCEEDED", item.diagnostic_span(),
                            format!("{function} exceeds the capability ceiling of cell {cell_name}"),
                            json!({"function": function, "cell": cell_name, "excess_caps": excess})));
                    }
                }
                check_function(item, function, &effects, platform, out);
            }
            ItemKind::Cell { members, .. } => for member in members {
                let CellMemberKind::Invariant(expr) = &member.kind else { continue };
                visit_exprs(expr, |expr| impure(expr, &effects, crate::Purity::Invariant, out));
            },
            _ => {}
        }
    }
}

fn is_hook_or_entry(sig: &Signature, state: Option<&str>) -> bool {
    match sig.name.member.as_deref() {
        Some("init" | "step" | "destroy") => true,
        Some(_) => sig.params.first().is_some_and(|param| {
            matches!(param.mode, Mode::In | Mode::InOut)
                && matches!(&param.ty.kind, TypeKind::Named(ty) if Some(ty.name.as_str()) == state)
        }),
        None => false,
    }
}

fn key(name: &QName) -> (&str, Option<&str>) {
    (&name.name, name.member.as_deref())
}

fn call_effects<'expr, 'caps>(expr: &'expr Expr, effects: &Effects<'caps>) -> Option<(&'expr QName, &'caps [String])> {
    let ExprKind::Call(callee, _) = &expr.kind else { return None };
    Some((callee, *effects.get(&key(callee))?))
}

fn cap_span<T>(node: &Node<T>, index: usize) -> &Span {
    node.cap_locations.as_deref().and_then(|loc| loc.names.get(index)).unwrap_or(&node.span)
}

fn check_names<T>(node: &Node<T>, caps: &[String], platform: &Platform, out: &mut Vec<Diagnostic>) {
    for (index, cap) in caps.iter().enumerate() {
        if !platform.has_cap(cap) {
            out.push(error("E_CAP_UNKNOWN", cap_span(node, index),
                format!("Unknown capability {cap}"), json!({"capability": cap})));
        }
    }
}

fn check_function(item: &Item, function: &Function, effects: &Effects<'_>, platform: &Platform, out: &mut Vec<Diagnostic>) {
    let sig = &function.signature;
    let caps = sig.caps.as_deref().unwrap_or_default();
    let mut used = BTreeSet::new();
    visit_block_exprs(&function.body, |expr| {
        let Some((callee, required)) = call_effects(expr, effects) else { return };
        let mut missing = Vec::new();
        for cap in required {
            if caps.contains(cap) {
                used.insert(cap.as_str());
            } else {
                missing.push(cap.as_str());
            }
        }
        if missing.is_empty() { return }
        missing.sort_unstable();
        missing.dedup();

        let callee = qname(callee);
        let caller = qname(&sig.name);
        let names = missing.join(", ");
        let mut diagnostic = error("E_CAP_MISSING", expr.diagnostic_span(),
            format!("{caller} must declare {names} to call {callee}"),
            json!({"caller": caller, "callee": callee, "missing_caps": missing}));
        if let Some(loc) = item.cap_locations.as_deref()
            && missing.iter().all(|cap| platform.has_cap(cap))
        {
            let description = format!("Declare {names} on {caller}");
            let replacement = match &sig.caps {
                None => format!(" caps [{names}]"),
                Some(caps) if caps.is_empty() => names,
                Some(_) => format!("{names}, "),
            };
            diagnostic.fixes.push(Fix { span: loc.insert.clone(), replacement, description });
        }
        out.push(diagnostic);
    });

    for (index, cap) in caps.iter().enumerate() {
        if !used.contains(cap.as_str()) && platform.has_cap(cap) {
            let caller = qname(&sig.name);
            let mut diagnostic = error("W_CAP_UNUSED", cap_span(item, index),
                format!("{caller} does not use capability {cap}"),
                json!({"function": caller, "capability": cap}));
            diagnostic.severity = Severity::Warning;
            out.push(diagnostic);
        }
    }
}

fn impure(expr: &Expr, effects: &Effects<'_>, purity: crate::Purity, out: &mut Vec<Diagnostic>) {
    let Some((callee, caps)) = call_effects(expr, effects) else { return };
    let callee = qname(callee);
    let (code, unit) = match purity {
        crate::Purity::Invariant => ("E_IMPURE_INVARIANT", "An invariant"),
        crate::Purity::Migrate => ("E_IMPURE_MIGRATE", "A migrate body"),
        crate::Purity::Eval => ("E_IMPURE_EVAL", "An eval unit"),
    };
    out.push(error(code, expr.diagnostic_span(), format!("{unit} cannot call effectful function {callee}"),
        json!({"callee": callee, "caps": caps})));
}

/// Effects of the calls in a unit, judged against the program's declared function capabilities.
pub(crate) fn check_unit(items: &[Item], visit: impl FnOnce(&mut dyn FnMut(&Expr)), allowed: &crate::Effects,
    out: &mut Vec<Diagnostic>)
{
    let effects = effect_table(items);
    visit(&mut |expr| match allowed {
        crate::Effects::Pure(purity) => impure(expr, &effects, *purity, out),
        crate::Effects::Within(caps) => {
            let Some((callee, required)) = call_effects(expr, &effects) else { return };
            let mut missing: Vec<_> = required.iter().filter(|cap| !caps.contains(cap)).map(String::as_str).collect();
            if missing.is_empty() { return }
            missing.sort_unstable();
            missing.dedup();
            let callee = qname(callee);
            out.push(error("E_CAP_MISSING", expr.diagnostic_span(),
                format!("This unit may not use {} to call {callee}", missing.join(", ")),
                json!({"caller": "unit", "callee": callee, "missing_caps": missing, "allowed_caps": caps})));
        }
    });
}
