//! Structured program IR. Source locations are for diagnostics and never for identity.
mod canonical;
mod layout;
mod lower;
mod manifest;
mod migrate;
mod reuse;
mod run_once;
mod walk;
mod wire;

pub use canonical::{PrefixError, parse_json, resolve_prefix};
use canonical::{canonical, digest, hash};
pub use layout::{ArrayCountError, BYTES, BYTES_MAX, BYTES_SIZE, STRING, FieldLayout, TypeLayout, TypeTable, array_count, intern_type, layouts};
pub use lower::{FrameSlot, lower, qname, signature, type_name};
pub use manifest::*;
pub use migrate::{MigrateFn, lower_migrate};
pub use run_once::*;
pub use reuse::{BaseIr, FinalizeReport, TOOLCHAIN, finalize_reusing, item_key, rebuild};
pub use walk::{item_expression_count, visit_block_exprs, visit_exprs};
use zorn_syntax::{Diagnostic, FileKind, ItemKind, Program, Span, SpanMap, diag::{DiagCodeInfo, Severity}};
use std::{collections::{BTreeMap, BTreeSet}, fmt::Write};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramIr {
    pub ast: Program,
    pub types: TypeTable,
    /// Qualified function/import name → signature identity.
    pub signatures: BTreeMap<String, String>,
    /// One slot per expression, in source preorder. `void` is a checked call result.
    pub expression_types: Vec<Option<String>>,
    pub frames: BTreeMap<String, Vec<FrameSlot>>,
    /// Destruction schedule per function, filled by the checker. Derived: excluded from `ir.json`
    /// and every hash, and empty after `lower` or `parse` until the program is checked again.
    pub drops: BTreeMap<String, DropPlan>,
}

/// Where generated code destroys owned bindings, so it need not repeat the ownership analysis.
/// Blocks and statements are identified by the byte offset at which their span starts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DropPlan {
    /// Owned bindings still live when control falls off the end of a block, in destruction order.
    /// The function body's entry includes live `move` parameters.
    pub block_exits: BTreeMap<usize, Vec<String>>,
    /// Owned bindings destroyed by a `return` (after its value is evaluated), `break` or `continue`,
    /// in destruction order.
    pub jumps: BTreeMap<usize, Vec<String>>,
    /// Assignment statements whose target has an owned type: the previous value is destroyed first.
    pub assignments: BTreeSet<usize>,
    /// Consuming matches (`match move p { … }` of an owned payload enum, §10.6.3): each arm that
    /// does not bind an owned payload destroys the scrutinee value when it begins; a binder owns it.
    pub consumed: BTreeSet<usize>,
}

pub struct FinalIr {
    pub ir_json: Vec<u8>,
    pub ir_hash: String,
    pub fn_body_hashes: BTreeMap<String, String>,
    pub manifest: Manifest,
    pub source: String,
    pub spans: SpanMap,
}

/// The lowercase hexadecimal SHA-256 of `bytes`, as in `ir_hash`.
pub fn digest_bytes(bytes: &[u8]) -> String { digest(bytes) }

pub fn ir_to_ast(ir: &ProgramIr) -> Program { ir.ast.clone() }

pub fn render_source(ir: &ProgramIr) -> (String, SpanMap) {
    zorn_syntax::fmt_program_spanned(&ir.ast)
}

pub fn render_pseudocode(ir: &ProgramIr) -> String {
    let mut out = String::new();
    for (n, t) in &ir.types {
        writeln!(out, "{n}: {} bytes, align {}, #{}", t.size, t.align, t.type_hash).unwrap();
        for field in &t.fields { writeln!(out, "  +{} {}: {}", field.offset, field.name, field.ty).unwrap(); }
    }
    for (n, h) in &ir.signatures { writeln!(out, "fn {n} #{h}").unwrap(); }
    out
}

pub fn emit(ir: &ProgramIr) -> Result<Vec<u8>, String> {
    Ok(canonical(&wire::encode(ir)?))
}

/// Rebuild layouts and signatures rather than trusting a remote machine's cached facts.
pub fn parse(bytes: &[u8]) -> Result<ProgramIr, String> {
    let value = parse_json(bytes)?;
    let (tree, slots) = wire::decode(&value)?;
    let source = zorn_syntax::fmt_program(&tree);
    let ir = from_source(&source, slots, Some(&tree))?;
    if wire::encode(&ir)? != value { return Err("non-canonical or inconsistent IR fields".into()); }
    Ok(ir)
}

/// The program of a canonical source and its expression type slots, as `parse` derives it.
fn from_source(source: &str, slots: Vec<Option<String>>, tree: Option<&Program>) -> Result<ProgramIr, String> {
    let (mut ast, _) = zorn_syntax::parse_program(source, "source.zorn");
    if let Some(ast) = &mut ast { zorn_syntax::resolve_module_calls(ast); }
    let ast = ast.filter(|ast| tree.is_none_or(|tree| ast == tree)).ok_or("IR tree has no canonical surface representation")?;
    let (mut ir, errors) = lower(ast);
    if let Some(e) = errors.first() { return Err(format!("{}: {}", e.code, e.message)); }
    if ir.expression_types.len() != slots.len() { return Err("incorrect number of expression types".into()); }
    for name in slots.iter().flatten() {
        if matches!(name.as_str(), "str" | "void") || ir.types.contains_key(name) { continue; }
        // Inferred types (e.g. an array literal) need not have appeared in any declaration.
        let (parsed, _) = zorn_syntax::parse_program(format!("struct T {{ value: {name} }}"), "ir.json");
        let Some(FileKind::Program(items)) = parsed.as_ref().map(|p| &p.kind) else { return Err(format!("invalid type {name}")); };
        let [item] = &items[..] else { return Err(format!("invalid type {name}")); };
        let ItemKind::Struct(s) = &item.kind else { return Err(format!("invalid type {name}")); };
        let [field] = &s.fields[..] else { return Err(format!("invalid type {name}")); };
        let ty = &field.kind.1;
        if type_name(ty) != *name { return Err(format!("invalid type {name}")); }
        intern_type(&mut ir.types, ty)?;
    }
    ir.expression_types = slots;
    Ok(ir)
}

pub fn finalize(ir: &ProgramIr, lineage: Option<&Lineage>) -> Result<FinalIr, String> {
    if ir.expression_types.iter().any(Option::is_none) { return Err("cannot finalize an untyped expression".into()); }
    let tree = wire::encode(ir)?;
    let ir_json = canonical(&tree);
    let ir_hash = digest(&ir_json);
    let mut fn_body_hashes = wire::body_hashes_from_wire(tree, &ir.types)?;
    let manifest = manifest::manifest(ir, &ir_hash, &fn_body_hashes, lineage)?;
    fn_body_hashes.retain(|name, _| !name.starts_with('@'));
    let (source, spans) = render_source(ir);
    Ok(FinalIr { ir_json, ir_hash, fn_body_hashes, manifest, source, spans })
}

fn diagnostic(code: &'static str, span: &Span, message: impl Into<String>) -> Diagnostic {
    Diagnostic { code, severity: Severity::Error, message: message.into(), span: span.clone(),
        details: serde_json::json!({}), fixes: Vec::new() }
}

macro_rules! codes {
    ($(($code:ident, $title:literal, $explanation:literal, $example:literal, $fix:literal)),+ $(,)?) => {
        pub const DIAG_CODES: &[DiagCodeInfo] = &[$(DiagCodeInfo { code:stringify!($code), title:$title,
            explanation:$explanation, example:$example, fix_hint:$fix }),+];
    };
}
codes![
    (E_UNKNOWN_TYPE, "Unknown type", "No such type is declared in the program.", "struct S { x: Missing }", "Declare the type or correct its name."),
    (E_DUPLICATE_DEF, "Duplicate declaration", "A name must identify one declaration.", "enum E { A } enum E { B }", "Remove or rename the second definition."),
    (E_DUPLICATE_FIELD, "Duplicate field", "A struct declares, and a struct literal initializes, each field exactly once.", "struct S { x: u8, x: u16 }", "Remove or rename the repeated field."),
    (E_LAYOUT_CYCLE, "Recursive layout", "A by-value containment cycle has no finite layout.", "struct S { x: S }", "Break the cycle with a handle."),
    (E_EMPTY_STRUCT, "Empty struct", "A C17 struct must have at least one field.", "struct S {}", "Add a field."),
    (E_ARENA_ELEM_NOT_COPY, "Owned arena element", "Arena elements must be Copy.", "Arena<Arena<u32>>", "Store Copy elements or handles instead."),
    (E_OPTION_ELEM_NOT_COPY, "Owned option payload", "Option payloads must be Copy.", "Option<Arena<u32>>", "Use a Copy payload."),
    (E_ARRAY_LEN_ZERO, "Zero-length array", "Inline arrays require at least one element.", "[u8; 0]", "Use a positive length."),
    (E_STR_NOT_STORABLE, "String is not storable", "Strings exist only at platform import boundaries.", "struct S { x: str }", "Remove the stored string."),
    (E_TARGET_UNSUPPORTED, "Unsupported target, build profile or layout", "The target is not little-endian LP64, the C compiler profile is not qualified, or a layout exceeds the ABI size limit.", "[u64; 4294967296]", "Use a qualified gcc or clang profile and keep layout sizes within the ABI's 32-bit limit."),
    (E_PATCH_HASH_MISMATCH, "Old type hash mismatch", "The supplied hash does not identify this base type.", "migrate S#deadbeef -> S (old) { return old; }", "Use the type hash from the base program."),
    (E_MIGRATE_UNKNOWN_TYPE, "Old type not found", "The migration references a type absent from the base program.", "migrate Missing#12345678 -> S (old) { return old; }", "Name a type in the base manifest."),
    (E_MIGRATE_ONLY_SYNTAX, "Expected migration", "A migration context requires a migrate declaration.", "migrate(in old.x)", "Use old-type references and sub-migrations inside a migrate block."),
];
