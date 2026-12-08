//! Run-once programs: the main block of top-level statements (DESIGN.md §10.6.1).

use zorn_syntax::{Block, ExprKind, FileKind, Item, ItemKind, Program};

use crate::walk;
use std::collections::{BTreeSet, HashMap};

/// The frame, drop-plan and diagnostic name of the main block; never a function name.
pub const MAIN_BLOCK: &str = "@main";
/// The name of the implicit cell of a run-once program.
pub const RUN_ONCE_CELL: &str = "main";
/// The state type of a run-once program: the exit status chosen by the main block (§10.6.5).
pub const RUN_ONCE_STATE: &str = "u8";
/// The built-in that writes one line to standard output, and the platform import it lowers to.
pub const PRINTLN: &str = "println";
pub const STDOUT_CAP: &str = "stdout";
pub const STDOUT_IMPORT: &str = "zorn_stdout_line";
pub const STDOUT_IMPORT_SIG: &str = "fn zorn_stdout_line(in str) caps [stdout] -> void";
/// The built-ins that read the program's arguments (§10.6.5), their capability and imports.
pub const ARG_COUNT: &str = "arg_count";
pub const ARG: &str = "arg";
pub const ARGS_CAP: &str = "args";
pub const ARG_COUNT_IMPORT: &str = "zorn_arg_count";
pub const ARG_LEN_IMPORT: &str = "zorn_arg_len";
pub const ARG_BYTE_IMPORT: &str = "zorn_arg_byte";
/// The built-in that ends the main block with an exit status (§10.6.5).
pub const EXIT: &str = "exit";

/// A platform import that a built-in lowers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltinImport {
    pub name: &'static str,
    pub sig: &'static str,
    pub cap: &'static str,
}

/// A built-in whose call is an effect: its capability and the platform imports it lowers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectBuiltin {
    pub name: &'static str,
    pub cap: &'static str,
    pub imports: &'static [BuiltinImport],
}

const STDOUT_LINE: BuiltinImport = BuiltinImport { name: STDOUT_IMPORT, sig: STDOUT_IMPORT_SIG, cap: STDOUT_CAP };
const ARG_COUNT_FN: BuiltinImport =
    BuiltinImport { name: ARG_COUNT_IMPORT, sig: "fn zorn_arg_count() caps [args] -> usize", cap: ARGS_CAP };
const ARG_LEN_FN: BuiltinImport =
    BuiltinImport { name: ARG_LEN_IMPORT, sig: "fn zorn_arg_len(usize) caps [args] -> usize", cap: ARGS_CAP };
const ARG_BYTE_FN: BuiltinImport =
    BuiltinImport { name: ARG_BYTE_IMPORT, sig: "fn zorn_arg_byte(usize, usize) caps [args] -> u8", cap: ARGS_CAP };

/// Every effectful built-in (DESIGN.md §§10.6.1, 10.6.5).
pub const EFFECT_BUILTINS: &[EffectBuiltin] = &[
    EffectBuiltin { name: PRINTLN, cap: STDOUT_CAP, imports: &[STDOUT_LINE] },
    EffectBuiltin { name: ARG_COUNT, cap: ARGS_CAP, imports: &[ARG_COUNT_FN] },
    EffectBuiltin { name: ARG, cap: ARGS_CAP, imports: &[ARG_COUNT_FN, ARG_LEN_FN, ARG_BYTE_FN] },
];

/// The effectful built-in named by an unqualified `name`.
pub fn effect_builtin_named(name: &str) -> Option<&'static EffectBuiltin> {
    EFFECT_BUILTINS.iter().find(|b| b.name == name)
}

/// The effectful built-in that `callee` names, if any.
pub fn effect_builtin(callee: &zorn_syntax::QName) -> Option<&'static EffectBuiltin> {
    if callee.member.is_some() { return None; }
    effect_builtin_named(&callee.name)
}

/// Whether `callee` names the `exit` built-in.
pub fn is_exit(callee: &zorn_syntax::QName) -> bool {
    callee.member.is_none() && callee.name == EXIT
}

/// The main block of a program, if it has one (the first, when a split program has several).
pub fn main_block(items: &[Item]) -> Option<&Block> {
    items.iter().find_map(|item| match &item.kind { ItemKind::Main(block) => Some(block), _ => None })
}

/// Whether `callee` names the `println` built-in.
pub fn is_println(callee: &zorn_syntax::QName) -> bool {
    callee.member.is_none() && callee.name == PRINTLN
}

/// The requested capabilities of a main block: the union of the capabilities of the effectful
/// calls written directly in it, sorted and without duplicates.
pub fn main_caps(items: &[Item], block: &Block) -> Vec<String> {
    let mut declarations = HashMap::new();
    for item in items {
        let sig = match &item.kind {
            ItemKind::Function(f) => &f.signature,
            ItemKind::Extern(e) => &e.signature,
            _ => continue,
        };
        declarations.entry((sig.name.name.as_str(), sig.name.member.as_deref()))
            .or_insert(sig.caps.as_deref().unwrap_or(&[]));
    }
    let mut caps = BTreeSet::new();
    walk::visit_block_exprs(block, |expr| {
        let ExprKind::Call(callee, _) = &expr.kind else { return };
        if let Some(builtin) = effect_builtin(callee) {
            caps.insert(builtin.cap);
        } else if let Some(required) = declarations.get(&(callee.name.as_str(), callee.member.as_deref())) {
            caps.extend(required.iter().map(String::as_str));
        }
    });
    caps.into_iter().map(str::to_owned).collect()
}

/// Whether any expression of the program calls `println`.
pub fn uses_println(ast: &Program) -> bool {
    let mut used = false;
    walk::expressions(ast, |expr| {
        if let ExprKind::Call(callee, _) = &expr.kind && is_println(callee) { used = true; }
    });
    used
}

/// The platform imports that the effectful built-ins called anywhere in the program lower to,
/// without duplicates, in [`EFFECT_BUILTINS`] order.
pub fn builtin_imports(ast: &Program) -> Vec<BuiltinImport> {
    let mut used = Vec::new();
    walk::expressions(ast, |expr| {
        if let ExprKind::Call(callee, _) = &expr.kind && let Some(builtin) = effect_builtin(callee) {
            for import in builtin.imports {
                if !used.contains(import) { used.push(*import); }
            }
        }
    });
    used
}

/// Whether a complete program is a run-once program.
pub fn is_run_once(ast: &Program) -> bool {
    matches!(&ast.kind, FileKind::Program(items) if main_block(items).is_some())
}
