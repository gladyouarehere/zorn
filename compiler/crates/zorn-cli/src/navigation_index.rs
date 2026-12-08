//! The optional static navigation index of one published generation (DESIGN.md §3 "Navigation
//! identities and spans", §6 "Optional navigation projections", §8.8).
//!
//! The index is a read-only, tool-side sidecar derived from a generation's canonical `ir.json`. It
//! records the definitions of the program (qualified identities, canonical spans, signature
//! identities, type hashes, field types and cell state types), every resolved call site and every
//! checked field projection, and serves the static §8.8 queries (`symbols`, `calls`, `accesses`,
//! `snippet`) from it. It is outside the bundle, manifest, ABI and checkpoint format and supplies
//! no verifier facts: a missing, corrupt or mismatched file is rebuilt from the IR.
//!
//! **Identity.** A store keeps one file per full `ir_hash` (`<ir_hash>.zornnav`). The file contains
//! no paths, timestamps or other build-local data, so builds of content-identical programs in
//! different directories produce identical bytes and identical answers. A rollback or a rebuild of
//! the same IR finds its own file again.
//!
//! **Verification.** Opening an index always decodes the IR with `zorn_ir::parse`, which proves that
//! the bytes are the canonical IR and rebuilds its canonical rendering. Spans are byte ranges in
//! that rendering. A stored file is served only if its checksum, format, version, `ir_hash`,
//! canonical-source digest, unit spans, unit keys and reverse tables all match what the IR implies.
//! Otherwise the index is rebuilt and published atomically (temporary file and `rename`).
//!
//! **Incremental update.** Facts are grouped by top-level declaration ("unit") with spans relative
//! to the declaration start. A unit's key hashes every input its facts depend on: the canonical
//! declaration text, the checked type of each of its expressions, the resolution of each call name
//! it contains, and the signature identities and type hashes of the definitions it declares. An
//! update copies the facts of units whose key is unchanged from the previous generation's index and
//! rebases them to the new declaration start, so moved declarations keep correct spans; every other
//! unit is recomputed. A reused unit is equal by construction to a recomputed one, so an updated
//! index is byte-identical to a cold build of the same IR.
//!
//! **Scope of the facts.** Calls and accesses are recorded inside function bodies (including hooks
//! and entries). Cell invariants and the main block of a run-once program are not functions, so
//! their sites have no `caller`/`function` identity and are not recorded. A call to an intrinsic has
//! no declaration and no row. The language has no dynamic dispatch, so every call row is `direct`.
//! A field projection is classified by the operation at its site: a load (including `move`) is a
//! direct read, a store target a direct write, a compound assignment both, an `in` argument a
//! possible read and an `inout` argument a possible read and write. The classification applies to
//! every projection of the place, so `w.player.pos = v` writes both `Player.pos` and `World.player`.
//! The extent `a.len` of a fixed array is computed, not a field, and has no row.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::time::Instant;

use zorn_codegen_c::write_atomic;
use zorn_ir::ProgramIr;
use zorn_syntax::{AssignOp, Block, CellMemberKind, Else, Expr, ExprKind, FileKind, ForIter, Item, ItemKind, Mode, Stmt,
    StmtKind};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// The `format` member of an index file.
pub const FORMAT: &str = "zorn.navigation-index";
/// The index format version. Any change to the encoding or to the facts derived from a program
/// increments it, so an older file is rebuilt rather than served.
pub const VERSION: u64 = 1;
/// The §8.8 request schema.
pub const SCHEMA: &str = "zorn.navigation/v1";
/// File name suffix of an index in a store directory.
pub const SUFFIX: &str = ".zornnav";
/// File name suffix of the canonical source an index refers to, stored next to it (§8.8.1).
pub const SOURCE_SUFFIX: &str = ".zorn";

const MAGIC: &[u8] = b"zorn.navigation-index/1\n";
const EXTENT: &str = "len";
pub(crate) const REQUEST_LIMIT: usize = 1 << 20;
pub(crate) const RESULT_LIMIT: usize = 64 << 10;
pub(crate) const U32_MAX: u64 = u32::MAX as u64;

// ---- Facts --------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefKind {
    Cell,
    Type,
    Field,
    Variant,
    Function,
}

impl DefKind {
    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "cell" => Self::Cell,
            "type" => Self::Type,
            "field" => Self::Field,
            "variant" => Self::Variant,
            "function" => Self::Function,
            _ => return None,
        })
    }
}

/// A static definition identity under one `ir_hash` (§3): its kind and canonical qualified spelling.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Def {
    pub kind: DefKind,
    pub name: String,
}

impl Def {
    fn new(kind: DefKind, name: impl Into<String>) -> Self { Def { kind, name: name.into() } }

    /// The unqualified spelling a `symbols` search without `::` or `.` matches.
    pub fn leaf(&self) -> &str {
        let name = self.name.rsplit("::").next().unwrap_or(&self.name);
        name.rsplit('.').next().unwrap_or(name)
    }
}

/// `direct` for a definite relation, `possible` for a conservative one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Certainty {
    Direct,
    Possible,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccessRole {
    Read,
    Write,
}

/// A declaration and the facts the IR states about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DefFact {
    pub def: Def,
    pub span: [u64; 2],
    /// A function's signature identity (`ProgramIr::signatures`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    /// A struct or enum's type hash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub type_hash: Option<String>,
    /// A field's declared type, or a payload variant's payload type.
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub ty: Option<String>,
    /// A cell's state type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}

/// A resolved call site in `caller`; `span` is the call expression.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallFact {
    pub caller: Def,
    pub callee: Def,
    pub span: [u64; 2],
    pub role: Certainty,
}

/// A checked projection of `field` in `function`; `span` is the projected place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccessFact {
    pub function: Def,
    pub field: Def,
    pub span: [u64; 2],
    pub role: AccessRole,
    pub access: Certainty,
}

trait Spanned: Serialize + Clone {
    fn span(&self) -> [u64; 2];
    fn span_mut(&mut self) -> &mut [u64; 2];
}

macro_rules! spanned {
    ($($t:ty),*) => {$(
        impl Spanned for $t {
            fn span(&self) -> [u64; 2] { self.span }
            fn span_mut(&mut self) -> &mut [u64; 2] { &mut self.span }
        }
    )*};
}
spanned!(DefFact, CallFact, AccessFact);

fn shifted<T: Spanned>(rows: &[T], delta: i128) -> Option<Vec<T>> {
    rows.iter().map(|row| {
        let mut row = row.clone();
        let [start, end] = row.span();
        let move_to = |offset: u64| u64::try_from(offset as i128 + delta).ok();
        *row.span_mut() = [move_to(start)?, move_to(end)?];
        Some(row)
    }).collect()
}

// ---- File format --------------------------------------------------------------------------------

/// The facts of one top-level declaration, with spans relative to its start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Unit {
    key: String,
    /// Absolute canonical span of the declaration.
    span: [u64; 2],
    definitions: Vec<DefFact>,
    calls: Vec<CallFact>,
    accesses: Vec<AccessFact>,
}

/// Row locations `[unit, row]` keyed by qualified definition name.
type Postings = BTreeMap<String, Vec<[u32; 2]>>;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reverse {
    calls_by_caller: Postings,
    calls_by_callee: Postings,
    accesses_by_function: Postings,
    accesses_by_field: Postings,
}

impl Reverse {
    fn of(units: &[Unit]) -> Self {
        let mut reverse = Reverse::default();
        for (u, unit) in units.iter().enumerate() {
            for (r, call) in unit.calls.iter().enumerate() {
                let at = [u as u32, r as u32];
                reverse.calls_by_caller.entry(call.caller.name.clone()).or_default().push(at);
                reverse.calls_by_callee.entry(call.callee.name.clone()).or_default().push(at);
            }
            for (r, access) in unit.accesses.iter().enumerate() {
                let at = [u as u32, r as u32];
                reverse.accesses_by_function.entry(access.function.name.clone()).or_default().push(at);
                reverse.accesses_by_field.entry(access.field.name.clone()).or_default().push(at);
            }
        }
        reverse
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct IndexFile {
    format: String,
    version: u64,
    ir_hash: String,
    source_sha256: String,
    source_bytes: u64,
    units: Vec<Unit>,
    reverse: Reverse,
}

/// `MAGIC`, the SHA-256 of the payload in hex and a newline, then the canonical JSON payload.
fn encode(file: &IndexFile) -> Vec<u8> {
    let payload = canonical(file);
    let mut bytes = Vec::with_capacity(MAGIC.len() + 65 + payload.len());
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(sha256_hex(&payload).as_bytes());
    bytes.push(b'\n');
    bytes.extend_from_slice(&payload);
    bytes
}

fn decode(bytes: &[u8]) -> Result<IndexFile, String> {
    let rest = bytes.strip_prefix(MAGIC).ok_or("not a navigation index of this format")?;
    if rest.len() < 65 || rest[64] != b'\n' { return Err("truncated header".into()); }
    let (digest, payload) = (&rest[..64], &rest[65..]);
    if sha256_hex(payload).as_bytes() != digest { return Err("payload checksum mismatch".into()); }
    let value = zorn_ir::parse_json(payload)?;
    let file: IndexFile = serde_json::from_value(value).map_err(|e| e.to_string())?;
    if canonical(&file) != payload { return Err("non-canonical payload".into()); }
    if file.format != FORMAT || file.version != VERSION { return Err("unsupported format or version".into()); }
    Ok(file)
}

fn canonical<T: Serialize>(value: &T) -> Vec<u8> {
    // `serde_json::Map` is ordered by key in this workspace, so this is the §3 canonical form.
    let value = serde_json::to_value(value).expect("navigation facts serialize");
    serde_json::to_vec(&value).expect("navigation facts serialize")
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

// ---- Extraction ---------------------------------------------------------------------------------

/// Why an index cannot be produced.
#[derive(Debug)]
pub enum IndexError {
    /// The bytes are not a canonical `ir.json`.
    InvalidIr(String),
    /// The IR decodes but contradicts the facts a checked program implies (an internal error).
    Inconsistent(String),
}

impl std::fmt::Display for IndexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            IndexError::InvalidIr(e) => write!(f, "invalid ir.json: {e}"),
            IndexError::Inconsistent(e) => write!(f, "inconsistent IR: {e}"),
        }
    }
}

impl std::error::Error for IndexError {}

/// A decoded generation: its IR, canonical rendering and the per-declaration inputs of the index.
struct Decoded {
    ir_hash: String,
    ir: ProgramIr,
    source: String,
    /// Expression slot of each expression node, identified by address.
    slots: HashMap<*const Expr, usize>,
    /// Declared functions and externs, by qualified name.
    callables: BTreeSet<String>,
    /// Field names of each struct.
    structs: HashMap<String, Vec<String>>,
    plans: Vec<Plan>,
}

/// One top-level declaration and its key.
struct Plan {
    item: usize,
    span: [u64; 2],
    key: String,
    defs: Vec<DefFact>,
    label: Def,
}

fn span_of(span: &zorn_syntax::Span) -> [u64; 2] { [span.start as u64, span.end as u64] }

fn decode_ir(ir_json: &[u8]) -> Result<Decoded, IndexError> {
    let ir_hash = sha256_hex(ir_json);
    let ir = zorn_ir::parse(ir_json).map_err(IndexError::InvalidIr)?;
    // `parse` accepts any spelling of the canonical tree; the key must be the hash of its bytes.
    if zorn_ir::emit(&ir).map_err(IndexError::InvalidIr)? != ir_json {
        return Err(IndexError::InvalidIr("not the canonical encoding of its IR".into()));
    }
    let (source, _) = zorn_ir::render_source(&ir);
    let FileKind::Program(items) = &ir.ast.kind else { return Err(IndexError::InvalidIr("not a program".into())) };

    let mut slots = HashMap::new();
    let mut ranges = Vec::with_capacity(items.len());
    let mut next = 0usize;
    for item in items {
        let first = next;
        let mut record = |e: &Expr| {
            slots.insert(e as *const Expr, next);
            next += 1;
        };
        // The same preorder as the IR's expression type slots (`zorn_ir::walk::program`).
        match &item.kind {
            ItemKind::Function(function) => zorn_ir::visit_block_exprs(&function.body, &mut record),
            ItemKind::Cell { members, .. } => for member in members {
                if let CellMemberKind::Invariant(e) = &member.kind { zorn_ir::visit_exprs(e, &mut record); }
            },
            ItemKind::Main(block) => zorn_ir::visit_block_exprs(block, &mut record),
            _ => {}
        }
        ranges.push(first..next);
    }
    if next != ir.expression_types.len() {
        return Err(IndexError::Inconsistent(format!("{next} expressions for {} type slots", ir.expression_types.len())));
    }

    let mut callables = BTreeSet::new();
    let mut structs = HashMap::new();
    for item in items {
        match &item.kind {
            ItemKind::Function(f) => { callables.insert(zorn_ir::qname(&f.signature.name)); }
            ItemKind::Extern(e) => { callables.insert(zorn_ir::qname(&e.signature.name)); }
            ItemKind::Struct(s) => {
                structs.insert(s.name.clone(), s.fields.iter().map(|f| f.kind.0.clone()).collect::<Vec<_>>());
            }
            _ => {}
        }
    }

    let mut plans = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let Some(defs) = definitions(&ir, item) else { continue };
        let span = span_of(&item.span);
        let text = source.get(item.span.start..item.span.end)
            .ok_or_else(|| IndexError::Inconsistent("declaration span outside the canonical source".into()))?;
        let mut callees = Vec::new();
        if let ItemKind::Function(function) = &item.kind {
            zorn_ir::visit_block_exprs(&function.body, |e| if let ExprKind::Call(q, _) = &e.kind {
                let name = zorn_ir::qname(q);
                let resolved = callables.contains(&name);
                callees.push(json!([name, resolved]));
            });
        }
        let relative = shifted(&defs, -(span[0] as i128))
            .ok_or_else(|| IndexError::Inconsistent("member outside its declaration".into()))?;
        let key = sha256_hex(&canonical(&json!({
            "version": VERSION,
            "text": text,
            "types": ir.expression_types[ranges[index].clone()],
            "callees": callees,
            "definitions": relative,
        })));
        let label = defs[0].def.clone();
        plans.push(Plan { item: index, span, key, defs: relative, label });
    }
    Ok(Decoded { ir_hash, ir, source, slots, callables, structs, plans })
}

/// The definitions an item declares, the item's own first, with absolute spans.
fn definitions(ir: &ProgramIr, item: &Item) -> Option<Vec<DefFact>> {
    let fact = |def: Def, span: &zorn_syntax::Span| DefFact {
        def, span: span_of(span), signature: None, type_hash: None, ty: None, state: None,
    };
    let mut defs = Vec::new();
    match &item.kind {
        ItemKind::Struct(s) => {
            let mut own = fact(Def::new(DefKind::Type, &s.name), &item.span);
            own.type_hash = ir.types.get(&s.name).map(|t| t.type_hash.clone());
            defs.push(own);
            for field in &s.fields {
                let mut row = fact(Def::new(DefKind::Field, format!("{}.{}", s.name, field.kind.0)), &field.span);
                row.ty = Some(zorn_ir::type_name(&field.kind.1));
                defs.push(row);
            }
        }
        ItemKind::Enum(e) => {
            let mut own = fact(Def::new(DefKind::Type, &e.name), &item.span);
            own.type_hash = ir.types.get(&e.name).map(|t| t.type_hash.clone());
            defs.push(own);
            for variant in &e.variants {
                let mut row = fact(Def::new(DefKind::Variant, format!("{}.{}", e.name, variant.kind.name())), &variant.span);
                row.ty = variant.kind.payload().map(zorn_ir::type_name);
                defs.push(row);
            }
        }
        ItemKind::Cell { name, members } => {
            let mut own = fact(Def::new(DefKind::Cell, name), &item.span);
            own.state = members.iter().find_map(|m| match &m.kind { CellMemberKind::State(s) => Some(s.clone()), _ => None });
            defs.push(own);
        }
        ItemKind::Function(f) => {
            let name = zorn_ir::qname(&f.signature.name);
            let mut own = fact(Def::new(DefKind::Function, &name), &item.span);
            own.signature = ir.signatures.get(&name).cloned();
            defs.push(own);
        }
        ItemKind::Extern(e) => {
            let name = zorn_ir::qname(&e.signature.name);
            let mut own = fact(Def::new(DefKind::Function, &name), &item.span);
            own.signature = ir.signatures.get(&name).cloned();
            defs.push(own);
        }
        ItemKind::Main(_) | ItemKind::Import(_) => return None,
    }
    Some(defs)
}

#[derive(Clone, Copy)]
enum Use {
    Read,
    Write,
    ReadWrite,
    In,
    InOut,
}

struct Extractor<'a> {
    decoded: &'a Decoded,
    function: Def,
    base: u64,
    calls: Vec<CallFact>,
    accesses: Vec<AccessFact>,
    error: Option<String>,
}

impl Extractor<'_> {
    fn relative(&self, span: &zorn_syntax::Span) -> [u64; 2] {
        [span.start as u64 - self.base, span.end as u64 - self.base]
    }

    fn block(&mut self, block: &Block) {
        for stmt in &block.kind { self.stmt(stmt); }
    }

    fn stmt(&mut self, stmt: &Stmt) {
        match &stmt.kind {
            StmtKind::Let { value, .. } => self.expr(value, Use::Read),
            StmtKind::Assign { place, op, value } => {
                self.expr(place, if matches!(op, AssignOp::Set) { Use::Write } else { Use::ReadWrite });
                self.expr(value, Use::Read);
            }
            StmtKind::If { cond, then, otherwise } => {
                self.expr(cond, Use::Read);
                self.block(then);
                match otherwise {
                    Some(Else::If(stmt)) => self.stmt(stmt),
                    Some(Else::Block(block)) => self.block(block),
                    None => {}
                }
            }
            StmtKind::While { cond, body } => {
                self.expr(cond, Use::Read);
                self.block(body);
            }
            StmtKind::For { iter, body, .. } => {
                match iter {
                    ForIter::Range(lo, hi) => {
                        self.expr(lo, Use::Read);
                        self.expr(hi, Use::Read);
                    }
                    ForIter::Handles(e) => self.expr(e, Use::Read),
                }
                self.block(body);
            }
            StmtKind::Match { value, arms } => {
                self.expr(value, Use::Read);
                for arm in &arms.kind { self.block(&arm.kind.1); }
            }
            StmtKind::Return(Some(e)) | StmtKind::Assert(e) | StmtKind::Call(e) => self.expr(e, Use::Read),
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
        }
    }

    fn expr(&mut self, e: &Expr, using: Use) {
        match &e.kind {
            ExprKind::Field(base, name) => {
                match self.owner(base, name) {
                    Some(Some(owner)) => {
                        let field = Def::new(DefKind::Field, format!("{owner}.{name}"));
                        let rows: &[(AccessRole, Certainty)] = match using {
                            Use::Read => &[(AccessRole::Read, Certainty::Direct)],
                            Use::Write => &[(AccessRole::Write, Certainty::Direct)],
                            Use::ReadWrite => &[(AccessRole::Read, Certainty::Direct), (AccessRole::Write, Certainty::Direct)],
                            Use::In => &[(AccessRole::Read, Certainty::Possible)],
                            Use::InOut => &[(AccessRole::Read, Certainty::Possible), (AccessRole::Write, Certainty::Possible)],
                        };
                        let span = self.relative(&e.span);
                        for &(role, access) in rows {
                            self.accesses.push(AccessFact { function: self.function.clone(), field: field.clone(), span, role, access });
                        }
                        self.expr(base, using);
                    }
                    // The extent of a fixed array consults the array place without a field.
                    Some(None) => self.expr(base, Use::Read),
                    None => {}
                }
            }
            ExprKind::Index(base, index) => {
                self.expr(base, using);
                self.expr(index, Use::Read);
            }
            ExprKind::Call(q, args) => {
                let name = zorn_ir::qname(q);
                if self.decoded.callables.contains(&name) {
                    self.calls.push(CallFact {
                        caller: self.function.clone(), callee: Def::new(DefKind::Function, name),
                        span: self.relative(&e.span), role: Certainty::Direct,
                    });
                }
                for arg in args {
                    let using = match arg.mode { Mode::Value | Mode::Move => Use::Read, Mode::In => Use::In, Mode::InOut => Use::InOut };
                    self.expr(&arg.value, using);
                }
            }
            ExprKind::Struct { fields, .. } => for (_, value) in fields { self.expr(value, Use::Read); },
            ExprKind::Array(items) => for item in items { self.expr(item, Use::Read); },
            ExprKind::Repeat(v, _) | ExprKind::ContextRepeat(v) | ExprKind::Some(v) | ExprKind::Migrate(v)
            | ExprKind::Move(v) | ExprKind::Unary(_, v) | ExprKind::VariantPayload(_, _, v)
            | ExprKind::Cast { value: v, .. } => self.expr(v, Use::Read),
            ExprKind::Binary(_, l, r) => {
                self.expr(l, Use::Read);
                self.expr(r, Use::Read);
            }
            ExprKind::Integer(_) | ExprKind::Float(_) | ExprKind::String(_) | ExprKind::Bool(_) | ExprKind::Name(_)
            | ExprKind::Variant(..) | ExprKind::None => {}
        }
    }

    /// The struct declaring `name` on the checked type of `base`: `Some(None)` for an array extent,
    /// `None` after recording an inconsistency.
    fn owner(&mut self, base: &Expr, name: &str) -> Option<Option<String>> {
        let decoded = self.decoded;
        let ty = decoded.slots.get(&(base as *const Expr)).and_then(|&slot| decoded.ir.expression_types[slot].as_deref());
        match ty {
            Some(ty) if decoded.structs.get(ty).is_some_and(|fields| fields.iter().any(|f| f == name)) => Some(Some(ty.to_string())),
            Some(ty) if ty.starts_with('[') && name == EXTENT => Some(None),
            other => {
                self.error.get_or_insert_with(|| format!("projection .{name} on {other:?} has no checked field declaration"));
                None
            }
        }
    }
}

fn extract(decoded: &Decoded, plan: &Plan) -> Result<Unit, IndexError> {
    let FileKind::Program(items) = &decoded.ir.ast.kind else { unreachable!("decode_ir accepts programs only") };
    let mut unit = Unit { key: plan.key.clone(), span: plan.span, definitions: plan.defs.clone(), calls: Vec::new(), accesses: Vec::new() };
    if let ItemKind::Function(function) = &items[plan.item].kind {
        let mut extractor = Extractor {
            decoded, function: plan.label.clone(), base: plan.span[0], calls: Vec::new(), accesses: Vec::new(), error: None,
        };
        extractor.block(&function.body);
        if let Some(error) = extractor.error { return Err(IndexError::Inconsistent(error)); }
        unit.calls = sorted_rows(extractor.calls);
        unit.accesses = sorted_rows(extractor.accesses);
    }
    Ok(unit)
}

/// Sort by span start, then end, then canonical row bytes, and drop duplicates (§8.8).
fn sorted_rows<T: Spanned>(rows: Vec<T>) -> Vec<T> {
    let mut keyed: Vec<_> = rows.into_iter().map(|row| ((row.span(), canonical(&row)), row)).collect();
    keyed.sort_by(|a, b| a.0.cmp(&b.0));
    keyed.dedup_by(|a, b| a.0 == b.0);
    keyed.into_iter().map(|(_, row)| row).collect()
}

// ---- The index ----------------------------------------------------------------------------------

/// A verified navigation index of one generation, ready to answer static §8.8 queries.
pub struct NavIndex {
    file: IndexFile,
    encoded: Vec<u8>,
    source: String,
    definitions: Vec<DefFact>,
    calls: Vec<CallFact>,
    accesses: Vec<AccessFact>,
    by_name: BTreeMap<String, Vec<usize>>,
    by_leaf: BTreeMap<String, Vec<usize>>,
    by_def: HashMap<Def, usize>,
    /// Absolute row number of the first call/access of each unit.
    call_base: Vec<usize>,
    access_base: Vec<usize>,
}

impl NavIndex {
    fn assemble(file: IndexFile, source: String) -> Self {
        let mut index = NavIndex {
            encoded: encode(&file), source, definitions: Vec::new(), calls: Vec::new(), accesses: Vec::new(),
            by_name: BTreeMap::new(), by_leaf: BTreeMap::new(), by_def: HashMap::new(),
            call_base: Vec::new(), access_base: Vec::new(), file,
        };
        for unit in &index.file.units {
            let delta = unit.span[0] as i128;
            index.definitions.extend(shifted(&unit.definitions, delta).expect("validated spans"));
            index.call_base.push(index.calls.len());
            index.calls.extend(shifted(&unit.calls, delta).expect("validated spans"));
            index.access_base.push(index.accesses.len());
            index.accesses.extend(shifted(&unit.accesses, delta).expect("validated spans"));
        }
        for (i, row) in index.definitions.iter().enumerate() {
            index.by_name.entry(row.def.name.clone()).or_default().push(i);
            index.by_leaf.entry(row.def.leaf().to_string()).or_default().push(i);
            index.by_def.entry(row.def.clone()).or_insert(i);
        }
        index
    }

    pub fn ir_hash(&self) -> &str { &self.file.ir_hash }
    /// The canonical `.zorn` rendering the spans refer to.
    pub fn source(&self) -> &str { &self.source }
    /// Declarations in canonical source order, with absolute spans.
    pub fn definitions(&self) -> &[DefFact] { &self.definitions }
    pub fn calls(&self) -> &[CallFact] { &self.calls }
    pub fn accesses(&self) -> &[AccessFact] { &self.accesses }
    /// The exact bytes of the index file.
    pub fn encoded(&self) -> &[u8] { &self.encoded }

    fn call_rows(&self, postings: &Postings, name: &str) -> Vec<CallFact> {
        postings.get(name).into_iter().flatten()
            .map(|&[u, r]| self.calls[self.call_base[u as usize] + r as usize].clone()).collect()
    }

    fn access_rows(&self, postings: &Postings, name: &str) -> Vec<AccessFact> {
        postings.get(name).into_iter().flatten()
            .map(|&[u, r]| self.accesses[self.access_base[u as usize] + r as usize].clone()).collect()
    }
}

/// Checks a decoded file against what its IR implies; `None` if it may be served.
fn mismatch(file: &IndexFile, decoded: &Decoded) -> Option<&'static str> {
    if file.ir_hash != decoded.ir_hash { return Some("ir_hash"); }
    if file.source_sha256 != sha256_hex(decoded.source.as_bytes()) || file.source_bytes != decoded.source.len() as u64 {
        return Some("canonical source");
    }
    if file.units.len() != decoded.plans.len() { return Some("units"); }
    for (unit, plan) in file.units.iter().zip(&decoded.plans) {
        if unit.key != plan.key || unit.span != plan.span || unit.definitions != plan.defs { return Some("unit key"); }
        if !rows_inside(unit, &decoded.source) { return Some("span"); }
    }
    if file.reverse != Reverse::of(&file.units) { return Some("reverse tables"); }
    None
}

/// Checks a published file against the canonical source it refers to, without the IR (§8.8.1): the
/// identity, the source digest, every span and the reverse tables. `None` if it may be served.
fn unservable(file: &IndexFile, ir_hash: &str, source: &str) -> Option<&'static str> {
    if file.ir_hash != ir_hash { return Some("ir_hash"); }
    if file.source_sha256 != sha256_hex(source.as_bytes()) || file.source_bytes != source.len() as u64 {
        return Some("canonical source");
    }
    let mut previous_end = 0;
    for unit in &file.units {
        let [start, end] = unit.span;
        if start < previous_end || start > end || end > file.source_bytes { return Some("span"); }
        if !source.is_char_boundary(start as usize) || !source.is_char_boundary(end as usize) { return Some("span"); }
        if unit.definitions.is_empty() || !rows_inside(unit, source) { return Some("span"); }
        previous_end = end;
    }
    if file.reverse != Reverse::of(&file.units) { return Some("reverse tables"); }
    None
}

/// Every relative span lies inside the unit, on code point boundaries of the canonical source.
fn rows_inside(unit: &Unit, source: &str) -> bool {
    let [start, end] = unit.span;
    let length = end.saturating_sub(start);
    let spans = unit.definitions.iter().map(Spanned::span)
        .chain(unit.calls.iter().map(Spanned::span))
        .chain(unit.accesses.iter().map(Spanned::span));
    for [a, b] in spans {
        if a > b || b > length { return false; }
        if !source.is_char_boundary((start + a) as usize) || !source.is_char_boundary((start + b) as usize) { return false; }
    }
    unit.calls.iter().all(|c| c.caller == unit.definitions[0].def)
        && unit.accesses.iter().all(|a| a.function == unit.definitions[0].def)
}

/// Builds the index of `ir_json` in memory, reusing units of `previous` whose key is unchanged.
/// Returns the index and the declarations whose facts were recomputed.
fn build(decoded: Decoded, previous: Option<&IndexFile>) -> Result<(NavIndex, Vec<Def>), IndexError> {
    let reusable: HashMap<&str, &Unit> = previous.map(|file| file.units.iter().map(|u| (u.key.as_str(), u)).collect())
        .unwrap_or_default();
    let mut units = Vec::with_capacity(decoded.plans.len());
    let mut recomputed = Vec::new();
    for plan in &decoded.plans {
        match reusable.get(plan.key.as_str()) {
            Some(old) if old.definitions == plan.defs && old.span[1] - old.span[0] == plan.span[1] - plan.span[0] => {
                units.push(Unit { span: plan.span, ..(*old).clone() });
            }
            _ => {
                units.push(extract(&decoded, plan)?);
                recomputed.push(plan.label.clone());
            }
        }
    }
    let reverse = Reverse::of(&units);
    let file = IndexFile {
        format: FORMAT.into(), version: VERSION, ir_hash: decoded.ir_hash.clone(),
        source_sha256: sha256_hex(decoded.source.as_bytes()), source_bytes: decoded.source.len() as u64, units, reverse,
    };
    if let Some(problem) = mismatch(&file, &decoded) {
        return Err(IndexError::Inconsistent(format!("freshly built index fails verification: {problem}")));
    }
    Ok((NavIndex::assemble(file, decoded.source), recomputed))
}

/// Builds the index of a canonical `ir.json` in memory without a store.
pub fn build_index(ir_json: &[u8]) -> Result<NavIndex, IndexError> {
    build(decode_ir(ir_json)?, None).map(|(index, _)| index)
}

/// [`build_index`] with the report of an index that is not published, for example because the
/// store cannot be trusted; `rejected` says why.
pub fn build_unpublished(ir_json: &[u8], rejected: &str) -> Result<(NavIndex, Report), IndexError> {
    let started = Instant::now();
    let (index, recomputed) = build(decode_ir(ir_json)?, None)?;
    let report = report(&index, Outcome::Built, Some(rejected.into()), None, recomputed, started, false, Some(rejected.into()));
    Ok((index, report))
}

// ---- The store ----------------------------------------------------------------------------------

/// What `IndexStore::open` did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// A stored, verified index was served.
    Loaded,
    /// Every unit was computed from the IR.
    Built,
    /// Some units were reused from the previous generation's index.
    Updated,
}

/// Counts, timing and disk usage of one `open`.
#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub ir_hash: String,
    pub outcome: Outcome,
    /// Why the stored file was not served: `missing`, or the failed check.
    pub rejected: Option<String>,
    /// The generation whose index supplied reused units.
    pub previous: Option<String>,
    pub units: u64,
    pub definitions: u64,
    pub calls: u64,
    pub accesses: u64,
    /// Declarations whose facts were computed in this call, in canonical order.
    pub recomputed: Vec<Def>,
    pub reused: u64,
    pub elapsed_us: u64,
    /// Size of the index file.
    pub disk_bytes: u64,
    /// Whether the index file now exists in the store. A failed publication is reported in
    /// `publish_error` and leaves the in-memory index usable.
    pub published: bool,
    pub publish_error: Option<String>,
}

/// A directory of index files, one per `ir_hash`.
pub struct IndexStore {
    dir: PathBuf,
}

impl IndexStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self { IndexStore { dir: dir.into() } }

    pub fn dir(&self) -> &Path { &self.dir }

    /// The file holding the index of `ir_hash`, a full lowercase SHA-256.
    pub fn path(&self, ir_hash: &str) -> PathBuf { self.dir.join(format!("{ir_hash}{SUFFIX}")) }

    fn read(&self, ir_hash: &str) -> Result<IndexFile, String> {
        match fs::read(self.path(ir_hash)) {
            Ok(bytes) => decode(&bytes),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Err("missing".into()),
            Err(e) => Err(format!("unreadable: {e}")),
        }
    }

    /// Serves the verified index of `ir_json`, rebuilding and publishing it when the stored file is
    /// missing, corrupt or does not match. `previous` names a generation (normally the one this IR
    /// replaced) whose valid index may supply unchanged units.
    pub fn open(&self, ir_json: &[u8], previous: Option<&str>) -> Result<(NavIndex, Report), IndexError> {
        let started = Instant::now();
        let decoded = decode_ir(ir_json)?;
        let ir_hash = decoded.ir_hash.clone();
        let rejected = match self.read(&ir_hash) {
            Ok(file) => match mismatch(&file, &decoded) {
                None => {
                    let index = NavIndex::assemble(file, decoded.source);
                    // A store written before the source was kept beside the index lacks it.
                    let sidecar = self.publish_source(&index);
                    let report = report(&index, Outcome::Loaded, None, None, Vec::new(), started, true, sidecar.err());
                    return Ok((index, report));
                }
                Some(problem) => format!("stale: {problem}"),
            },
            Err(reason) => reason,
        };
        let old = previous.filter(|p| *p != ir_hash).and_then(|p| self.read(p).ok()).filter(|f| previous == Some(f.ir_hash.as_str()));
        let (index, recomputed) = build(decoded, old.as_ref())?;
        let reused = recomputed.len() < index.file.units.len() && old.is_some();
        let outcome = if reused { Outcome::Updated } else { Outcome::Built };
        let from = reused.then(|| old.map(|f| f.ir_hash)).flatten();
        let publish = self.publish(&index);
        let report = report(&index, outcome, Some(rejected), from, recomputed, started, publish.is_ok(), publish.err());
        Ok((index, report))
    }

    fn publish(&self, index: &NavIndex) -> Result<(), String> {
        self.publish_source(index)?;
        write_atomic(&self.path(index.ir_hash()), index.encoded()).map_err(|e| e.to_string())
    }

    /// Writes the canonical source beside the index unless the stored copy is already exact.
    fn publish_source(&self, index: &NavIndex) -> Result<(), String> {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&self.dir).map_err(|e| e.to_string())?;
        let path = self.source_path(index.ir_hash());
        if fs::read(&path).is_ok_and(|bytes| bytes == index.source.as_bytes()) { return Ok(()); }
        write_atomic(&path, index.source.as_bytes()).map_err(|e| e.to_string())
    }

    /// The file holding the canonical source of `ir_hash`.
    pub fn source_path(&self, ir_hash: &str) -> PathBuf { self.dir.join(format!("{ir_hash}{SOURCE_SUFFIX}")) }

    /// Serves the published index of `ir_hash` without its IR (§8.8.1). The index was verified
    /// against the IR when it was built; this checks the file's checksum, format, version and
    /// identity, the digest of the canonical source stored beside it, every span and the reverse
    /// tables. An error names why the entry cannot be served (`missing`, a failed check, or an I/O
    /// error).
    pub fn load(&self, ir_hash: &str) -> Result<(NavIndex, Loaded), String> {
        let bytes = match fs::read(self.path(ir_hash)) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err("missing".into()),
            Err(e) => return Err(format!("unreadable: {e}")),
        };
        let file = decode(&bytes)?;
        let source = match fs::read(self.source_path(ir_hash)) {
            Ok(source) => source,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err("missing source".into()),
            Err(e) => return Err(format!("unreadable source: {e}")),
        };
        let read = Loaded { index_bytes: bytes.len() as u64, source_bytes: source.len() as u64 };
        let source = String::from_utf8(source).map_err(|_| "stale: canonical source".to_string())?;
        if let Some(problem) = unservable(&file, ir_hash, &source) { return Err(format!("stale: {problem}")); }
        Ok((NavIndex::assemble(file, source), read))
    }
}

/// The bytes [`IndexStore::load`] read from the store.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Loaded {
    pub index_bytes: u64,
    pub source_bytes: u64,
}

impl Report {
    /// The report of an index served by [`IndexStore::load`] since `started`.
    pub fn served(index: &NavIndex, started: Instant) -> Report {
        report(index, Outcome::Loaded, None, None, Vec::new(), started, true, None)
    }
}

#[allow(clippy::too_many_arguments)]
fn report(
    index: &NavIndex, outcome: Outcome, rejected: Option<String>, previous: Option<String>, recomputed: Vec<Def>,
    started: Instant, published: bool, publish_error: Option<String>,
) -> Report {
    let units = index.file.units.len() as u64;
    Report {
        ir_hash: index.ir_hash().to_string(), outcome, rejected, previous,
        units, definitions: index.definitions.len() as u64, calls: index.calls.len() as u64, accesses: index.accesses.len() as u64,
        reused: units - recomputed.len() as u64, recomputed,
        elapsed_us: started.elapsed().as_micros().min(u64::MAX as u128) as u64,
        disk_bytes: index.encoded.len() as u64, published, publish_error,
    }
}

// ---- Static queries (§8.8) ----------------------------------------------------------------------

/// The published live base a request is pinned to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Base {
    pub target: String,
    pub generation: u64,
    pub ir_hash: String,
    pub commit_id: Option<u64>,
}

/// A §8.8 error payload: `code` and `details`.
#[derive(Debug, Clone, PartialEq)]
pub struct Refusal {
    pub code: &'static str,
    pub details: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub enum QueryError {
    Refused(Refusal),
    /// A `visible_objects` or `property_owners` query: renderer evidence, not this index, answers it.
    NotStatic,
    /// The serving view's current base names a different program than this index.
    WrongIndex,
}

impl From<Refusal> for QueryError {
    fn from(refusal: Refusal) -> Self { QueryError::Refused(refusal) }
}

pub(crate) fn bad_request() -> Refusal { Refusal { code: "E_BAD_REQUEST", details: json!({}) } }

pub(crate) fn bad_reason(reason: &str) -> Refusal { Refusal { code: "E_BAD_REQUEST", details: json!({"reason": reason}) } }

pub(crate) fn fields<'a>(value: &'a Value, required: &[&str], optional: &[&str]) -> Result<&'a serde_json::Map<String, Value>, Refusal> {
    let object = value.as_object().ok_or_else(bad_request)?;
    let known = |k: &String| required.contains(&k.as_str()) || optional.contains(&k.as_str());
    if !required.iter().all(|k| object.contains_key(*k)) || !object.keys().all(known) { return Err(bad_request()); }
    Ok(object)
}

pub(crate) fn opaque_id(value: &Value) -> Option<String> {
    let text = value.as_str()?;
    let valid = (1..=64).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    valid.then(|| text.to_string())
}

pub(crate) fn parse_base(value: &Value) -> Result<Base, Refusal> {
    let object = fields(value, &["target", "generation", "ir_hash", "commit_id"], &[])?;
    let hash = object["ir_hash"].as_str().filter(|h| h.len() == 64 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
    let commit = &object["commit_id"];
    Ok(Base {
        target: opaque_id(&object["target"]).ok_or_else(bad_request)?,
        generation: object["generation"].as_u64().ok_or_else(bad_request)?,
        ir_hash: hash.ok_or_else(bad_request)?.to_string(),
        commit_id: if commit.is_null() { None } else { Some(commit.as_u64().ok_or_else(bad_request)?) },
    })
}

fn parse_def(value: &Value) -> Result<Def, Refusal> {
    let object = fields(value, &["kind", "name"], &[])?;
    let kind = object["kind"].as_str().and_then(DefKind::parse).ok_or_else(bad_request)?;
    Ok(Def::new(kind, object["name"].as_str().ok_or_else(bad_request)?))
}

fn choice<'a>(value: &Value, choices: &[&'a str]) -> Result<&'a str, Refusal> {
    let text = value.as_str().ok_or_else(bad_request)?;
    choices.iter().find(|c| **c == text).copied().ok_or_else(bad_request)
}

enum Query {
    Symbols { name: String, kind: Option<DefKind> },
    Calls { def: Def, incoming: bool },
    Accesses { def: Def, role: AccessRole },
    Snippet { def: Def },
}

fn parse_query(value: &Value) -> Result<Option<Query>, Refusal> {
    let kind = value.get("kind").and_then(Value::as_str).ok_or_else(bad_request)?;
    Ok(Some(match kind {
        "symbols" => {
            let object = fields(value, &["kind", "name"], &["def_kind"])?;
            let def_kind = match object.get("def_kind") {
                Some(kind) => Some(kind.as_str().and_then(DefKind::parse).ok_or_else(bad_request)?),
                None => None,
            };
            Query::Symbols { name: object["name"].as_str().ok_or_else(bad_request)?.to_string(), kind: def_kind }
        }
        "calls" => {
            let object = fields(value, &["kind", "def", "direction"], &[])?;
            let def = parse_def(&object["def"])?;
            let incoming = choice(&object["direction"], &["incoming", "outgoing"])? == "incoming";
            if def.kind != DefKind::Function { return Err(bad_request()); }
            Query::Calls { def, incoming }
        }
        "accesses" => {
            let object = fields(value, &["kind", "def", "mode"], &[])?;
            let def = parse_def(&object["def"])?;
            let role = if choice(&object["mode"], &["read", "write"])? == "read" { AccessRole::Read } else { AccessRole::Write };
            if def.kind != DefKind::Field { return Err(bad_request()); }
            Query::Accesses { def, role }
        }
        "snippet" => Query::Snippet { def: parse_def(&fields(value, &["kind", "def"], &[])?["def"])? },
        "visible_objects" | "property_owners" => return Ok(None),
        _ => return Err(bad_request()),
    }))
}

pub(crate) fn page_bound(value: Option<&Value>, range: std::ops::RangeInclusive<u64>, default: u64) -> Result<u64, Refusal> {
    match value {
        None => Ok(default),
        Some(value) => value.as_u64().filter(|v| range.contains(v)).ok_or_else(bad_request),
    }
}

/// A parsed static request whose base equals the serving view's current base.
struct Checked {
    base: Base,
    query: Query,
    offset: u64,
    limit: u64,
}

fn check_request(request: &[u8], current: &Base) -> Result<Checked, QueryError> {
    if request.len() > REQUEST_LIMIT { return Err(bad_request().into()); }
    let request = zorn_ir::parse_json(request).map_err(|_| bad_request())?;
    let object = fields(&request, &["schema", "base", "query"], &["offset", "limit"])?;
    if object["schema"].as_str() != Some(SCHEMA) { return Err(bad_request().into()); }
    let base = parse_base(&object["base"])?;
    let Some(query) = parse_query(&object["query"])? else { return Err(QueryError::NotStatic) };
    let snippet = matches!(query, Query::Snippet { .. });
    let offset = page_bound(object.get("offset"), 0..=U32_MAX, 0)?;
    let limit = if snippet { page_bound(object.get("limit"), 4..=4096, 4096)? } else { page_bound(object.get("limit"), 1..=64, 16)? };
    if base != *current {
        return Err(Refusal { code: "E_NAVIGATION_STALE_BASE", details: json!({"expected": base, "actual": current}) }.into());
    }
    Ok(Checked { base, query, offset, limit })
}

/// Validates a static §8.8 request and compares its base with `current` without an index: the
/// refusals [`NavIndex::query`] gives before it reads any fact (malformed request, stale base, a
/// visual query). A serving view uses it to refuse before resolving an index.
pub fn precheck(request: &[u8], current: &Base) -> Result<(), QueryError> {
    check_request(request, current).map(|_| ())
}

impl NavIndex {
    /// Answers one static §8.8 request against this generation. `current` is the base the serving
    /// view read from the published program in the same coherent observation; the caller has
    /// already authorized the request (§8.8 "Authorization").
    pub fn query(&self, request: &[u8], current: &Base) -> Result<Value, QueryError> {
        let Checked { base, query, offset, limit } = check_request(request, current)?;
        if current.ir_hash != self.file.ir_hash { return Err(QueryError::WrongIndex); }

        let result = match query {
            Query::Snippet { def } => self.snippet(&base, &def, offset, limit)?,
            Query::Symbols { name, kind } => {
                let qualified = name.contains("::") || name.contains('.');
                let table = if qualified { &self.by_name } else { &self.by_leaf };
                let rows: Vec<Value> = sorted_rows(table.get(&name).into_iter().flatten().map(|&i| &self.definitions[i])
                    .filter(|row| kind.is_none_or(|k| row.def.kind == k))
                    .map(|row| SymbolRow { def: row.def.clone(), span: row.span }).collect())
                    .iter().map(|row| serde_json::to_value(row).expect("row")).collect();
                let status = match rows.len() { 0 => "no_match", 1 => "ok", _ => "ambiguous" };
                page(&base, status, rows, offset, limit)?
            }
            Query::Calls { def, incoming } => {
                let postings = if incoming { &self.file.reverse.calls_by_callee } else { &self.file.reverse.calls_by_caller };
                let rows = values(sorted_rows(self.call_rows(postings, &def.name)));
                page(&base, if rows.is_empty() { "no_match" } else { "ok" }, rows, offset, limit)?
            }
            Query::Accesses { def, role } => {
                let rows = self.access_rows(&self.file.reverse.accesses_by_field, &def.name).into_iter()
                    .filter(|row| row.role == role).collect();
                let rows = values(sorted_rows(rows));
                page(&base, if rows.is_empty() { "no_match" } else { "ok" }, rows, offset, limit)?
            }
        };
        if serde_json::to_vec(&result).map_or(true, |bytes| bytes.len() > RESULT_LIMIT) {
            return Err(bad_reason("result_limit").into());
        }
        Ok(result)
    }

    fn snippet(&self, base: &Base, def: &Def, offset: u64, limit: u64) -> Result<Value, Refusal> {
        let Some(&i) = self.by_def.get(def) else {
            return Ok(json!({"base": base, "status": "no_match", "span": null, "text": "", "next_offset": null}));
        };
        let [start, end] = self.definitions[i].span;
        if end - start > U32_MAX { return Err(bad_reason("result_limit")); }
        let bytes = self.source.as_bytes();
        let left = start.saturating_add(offset).min(end);
        if !self.source.is_char_boundary(left as usize) { return Err(bad_reason("snippet_offset")); }
        let mut right = left.saturating_add(limit).min(end);
        while !self.source.is_char_boundary(right as usize) { right -= 1; }
        let text = std::str::from_utf8(&bytes[left as usize..right as usize]).expect("code point boundaries");
        let next = (right < end).then(|| right - start);
        Ok(json!({"base": base, "status": "ok", "span": [left, right], "text": text, "next_offset": next}))
    }
}

#[derive(Clone, Serialize)]
struct SymbolRow {
    def: Def,
    span: [u64; 2],
}

impl Spanned for SymbolRow {
    fn span(&self) -> [u64; 2] { self.span }
    fn span_mut(&mut self) -> &mut [u64; 2] { &mut self.span }
}

fn values<T: Serialize>(rows: Vec<T>) -> Vec<Value> {
    rows.iter().map(|row| serde_json::to_value(row).expect("row")).collect()
}

pub(crate) fn page(base: &Base, status: &str, rows: Vec<Value>, offset: u64, limit: u64) -> Result<Value, Refusal> {
    let total = u32::try_from(rows.len()).map_err(|_| bad_reason("result_limit"))? as u64;
    let end = offset + limit;
    let items: Vec<Value> = rows.into_iter().skip(offset as usize).take(limit as usize).collect();
    let next = (end < total).then_some(end);
    Ok(json!({"base": base, "status": status, "total": total, "items": items, "next_offset": next}))
}
