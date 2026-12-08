//! Lowering of a verified migration plan to C (DESIGN.md §4.9, §6, §7.3; ticket tk-c935fa).
//!
//! A migrating bundle carries, besides the new program:
//!
//! - the **old types** its migration reads, declared from the layouts recorded in the base program's
//!   IR and proven with `_Static_assert`, so a disagreement with the running process's layout is a
//!   compile error rather than a corrupted state. An old struct or enum is `zorn_o_<Name>_<hash8>`.
//!   An old type whose full hash equals that of the new type of the same name *is* that type (the
//!   checker treats the two as one language type), so it shares the new C type; its base layout is
//!   still proven against it.
//! - one conversion per plan entry, `void zorn_m_<n>(zorn_ctx_t *ctx, const Old *old, New *out)`, which
//!   reads the old value only through the `const` view and builds the new one in place.
//! - the root hook `zorn_g_migrate(ctx, old_state, new_state)` of the descriptor.
//!
//! Arena conversions keep every slot index, generation and the free list
//! (`api->arena_clone_shape`) and convert only the occupied slots; their loops poll at a safepoint
//! on every back-edge. Trap sites of derived conversions name the function "derived migration of
//! `T`"; those of user conversions name the `migrate` block and point into the patch source.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write;

use zorn_check::{CheckedMigrate, MigrationPlan};
use zorn_ir::{MigrationKind, ProgramIr, TypeLayout, TypeTable};
use zorn_syntax::{Expr, PatchItemKind};
use serde_json::json;

use crate::lower::{Callee, FnLower, MigrationLowering, Program, no_span};
use crate::names;
use crate::types::CTypes;
use crate::CodegenError;

fn internal(message: impl Into<String>) -> CodegenError {
    CodegenError::new("E_INTERNAL", message, json!({}))
}

/// What the generator needs besides the merged program to build a migrating bundle.
pub(crate) struct PatchPart<'a> {
    /// The running program the patch was verified against.
    pub base: &'a ProgramIr,
    pub plan: &'a MigrationPlan,
    pub bodies: &'a [CheckedMigrate],
    /// The text the spans of the `migrate` declarations refer to.
    pub patch_source: &'a str,
}

/// The C type keys of a migration: base-program types are respelled `Name#<full hash>` unless the
/// new program has the same type under that name.
pub(crate) struct TypeSpace {
    /// Declared and proven types outside the merged program's table.
    pub extra: TypeTable,
    /// Every base-program type the plan reads (transitively), with its key and base layout.
    old: Vec<(String, TypeLayout)>,
    /// Plan entries' C keys: (old, new).
    steps: Vec<(String, String)>,
    /// Normalized expression types of each user body, in `bodies` order.
    body_types: Vec<Vec<Option<String>>>,
}

/// Rewrites every type name of `spelling` (an identifier, optionally followed by `#hash`).
///
/// A handle is nominal: `Handle<T>` is identified by the spelling of `T` alone (its type hash does
/// not depend on `T`'s definition), so the old and new programs share every handle type. Names
/// inside `Handle<…>` are therefore never passed to `name`; their hashes are dropped.
pub(crate) fn respell(spelling: &str, mut name: impl FnMut(&str, Option<&str>) -> String) -> String {
    let bytes = spelling.as_bytes();
    let mut out = String::with_capacity(spelling.len());
    let mut i = 0;
    // Angle-bracket depth inside the outermost `Handle<`, if any.
    let mut handle_depth = 0usize;
    while i < bytes.len() {
        let c = bytes[i];
        if c.is_ascii_alphabetic() || c == b'_' {
            let start = i;
            loop {
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') { i += 1; }
                // A module-qualified type name `module::Name` is one name (DESIGN.md §10.6.6).
                if spelling[i..].starts_with("::") && bytes.get(i + 2).is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_') {
                    i += 2;
                } else {
                    break;
                }
            }
            let ident = &spelling[start..i];
            let hash = if i < bytes.len() && bytes[i] == b'#' {
                let h = i + 1;
                i = h;
                while i < bytes.len() && bytes[i].is_ascii_hexdigit() { i += 1; }
                Some(&spelling[h..i])
            } else { None };
            if handle_depth > 0 {
                out.push_str(ident);
            } else if ident == "Handle" && bytes.get(i) == Some(&b'<') {
                out.push_str(ident);
                out.push('<');
                i += 1;
                handle_depth = 1;
            } else {
                out.push_str(&name(ident, hash));
            }
        } else {
            match c {
                b'<' if handle_depth > 0 => handle_depth += 1,
                b'>' if handle_depth > 0 => handle_depth -= 1,
                _ => {}
            }
            out.push(c as char);
            i += 1;
        }
    }
    out
}

fn named(t: &TypeLayout) -> bool { matches!(t.kind.as_str(), "struct" | "enum" | "payload_enum") }

/// The C type key of the base-program named type `name` with full hash `hash`: the new program's
/// type of that name if it has the same full hash, otherwise `Name#<full hash>`.
fn base_type_key(new: &TypeTable, name: &str, hash: &str) -> String {
    if new.get(name).is_some_and(|t| named(t) && t.type_hash == hash) { name.into() } else { format!("{name}#{hash}") }
}

impl TypeSpace {
    pub fn new(part: &PatchPart, new: &TypeTable) -> Result<Self, CodegenError> {
        let base = &part.base.types;
        let old_name = |name: &str, hash: &str| base_type_key(new, name, hash);
        // A spelling of the base program (no hashes) → key.
        let qualify = |s: &str| respell(s, |ident, _| match base.get(ident) {
            Some(t) if named(t) => old_name(ident, &t.type_hash),
            _ => ident.into(),
        });
        // A checked spelling (base types carry `#hash`) → key.
        let normalize = |s: &str| respell(s, |ident, hash| match hash {
            Some(h) => old_name(ident, h),
            None => ident.into(),
        });
        let rewrite = |key: String, t: &TypeLayout, edge: &dyn Fn(&str) -> String| {
            let mut t = t.clone();
            t.name = if named(&t) { key.split('#').next().unwrap_or(&key).into() } else { key.clone() };
            for f in &mut t.fields { f.ty = edge(&f.ty); }
            // A handle's element is nominal (see `respell`); it is not a type this layout contains.
            t.elem = if t.kind == "handle" { t.elem.as_deref().map(|e| respell(e, |n, _| n.into())) } else { t.elem.as_deref().map(edge) };
            (key, t)
        };

        // Every layout a key can resolve to, besides the new program's own table.
        let mut universe: TypeTable = BTreeMap::new();
        for (k, t) in base {
            let (key, t) = rewrite(qualify(k), t, &qualify);
            if !new.contains_key(&key) { universe.entry(key).or_insert(t); }
        }
        for body in part.bodies {
            for (k, t) in &body.body.new_types {
                // Qualified keys keep their base spellings inside (zorn-check `CheckedBody::new_types`).
                let (key, t) = if k.contains('#') { rewrite(normalize(k), t, &qualify) } else { rewrite(k.clone(), t, &|s| s.into()) };
                if !new.contains_key(&key) { universe.entry(key).or_insert(t); }
            }
        }

        let mut needed = Vec::new();
        let steps: Vec<(String, String)> = part.plan.plan.iter().map(|s| (qualify(&s.from_type), s.to_type.clone())).collect();
        for (from, to) in &steps { needed.push(from.clone()); needed.push(to.clone()); }
        let body_types: Vec<Vec<Option<String>>> = part.bodies.iter().map(|b| {
            b.body.expression_types.iter().map(|t| Some(normalize(t))).collect()
        }).collect();
        for types in &body_types {
            needed.extend(types.iter().flatten().filter(|t| !matches!(t.as_str(), "str" | "void")).cloned());
        }

        let mut extra = TypeTable::new();
        while let Some(key) = needed.pop() {
            if new.contains_key(&key) || extra.contains_key(&key) || names::primitive_c(&key).is_some() { continue; }
            let t = universe.get(&key).cloned().ok_or_else(|| internal(format!("migration type {key} has no layout")))?;
            needed.extend(t.fields.iter().map(|f| f.ty.clone()).chain(t.elem.clone().filter(|_| t.kind != "handle")));
            extra.insert(key, t);
        }

        // The base-program types the plan reads, for the layout proof.
        let mut old = Vec::new();
        let mut seen = BTreeSet::new();
        let mut pending: Vec<&str> = part.plan.plan.iter().map(|s| s.from_type.as_str()).collect();
        while let Some(name) = pending.pop() {
            if !seen.insert(name) { continue; }
            let Some(t) = base.get(name) else { continue };
            pending.extend(t.fields.iter().map(|f| f.ty.as_str()).chain(t.elem.as_deref().filter(|_| t.kind != "handle")));
            if t.kind != "primitive" { old.push((qualify(name), t.clone())); }
        }
        Ok(TypeSpace { extra, old, steps, body_types })
    }

    /// `_Static_assert`s of the base layouts of every old type the plan reads, against the C type
    /// that represents it here.
    pub fn proofs(&self, ct: &CTypes) -> String {
        let mut out = String::new();
        for (key, t) in &self.old {
            let c = ct.c(key);
            let label = format!("old {}", key.replace('?', ""));
            writeln!(out, "_Static_assert(sizeof({c}) == {}, \"IDL sizeof mismatch: {label}\");", t.size).unwrap();
            writeln!(out, "_Static_assert(_Alignof({c}) == {}, \"IDL alignof mismatch: {label}\");", t.align).unwrap();
            let mut offset = |member: &str, at: u32, what: &str| {
                writeln!(out, "_Static_assert(offsetof({c}, {member}) == {at}, \"IDL offsetof mismatch: {label}{what}\");").unwrap();
            };
            match t.kind.as_str() {
                "struct" => for f in &t.fields { offset(&names::field(&f.name), f.offset, &format!(".{}", f.name)); },
                "array" => offset("e", 0, "[0]"),
                "option" => {
                    offset("tag", 0, ".tag");
                    offset("value", t.payload_offset.unwrap_or(0), ".value");
                }
                "payload_enum" => {
                    offset("tag", 0, ".tag");
                    offset("payload", t.payload_offset.unwrap_or(0), ".payload");
                }
                _ => {}
            }
        }
        out
    }
}

/// The C code of a migration.
pub(crate) struct MigrationCode {
    pub prototypes: String,
    pub code: String,
    /// Functions that sample their frame address at entry (user conversions and the root hook).
    pub checked: Vec<String>,
    /// `migrate_from_hash` of the descriptor.
    pub from_hash: String,
}

struct Emitter<'s, 'p, 'a> {
    prog: &'p mut Program<'a>,
    space: &'s TypeSpace,
    part: &'s PatchPart<'s>,
    /// Plan entry by (old spelling, new spelling) of the planner.
    by_pair: HashMap<(&'s str, &'s str), usize>,
    clones: BTreeMap<String, String>,
    helpers: String,
    helper_protos: String,
}

/// Emits every conversion of the plan and the root hook. Trap sites are appended to `prog.sites`.
pub(crate) fn emit(prog: &mut Program, part: &PatchPart, space: &TypeSpace) -> Result<MigrationCode, CodegenError> {
    let plan = &part.plan.plan;
    let root = plan.iter().rposition(|s| s.from == part.plan.from_state_hash && s.to == part.plan.to_state_hash)
        .ok_or_else(|| internal("the migration plan has no root conversion"))?;
    let by_pair = plan.iter().enumerate().map(|(i, s)| ((s.from_type.as_str(), s.to_type.as_str()), i)).collect();
    let mut e = Emitter { prog, space, part, by_pair, clones: BTreeMap::new(), helpers: String::new(), helper_protos: String::new() };
    let mut prototypes = String::new();
    let mut code = String::new();
    let mut checked = Vec::new();
    for n in 0..plan.len() {
        let (old, new) = e.c_pair(n);
        writeln!(prototypes, "static void {}(zorn_ctx_t *ctx, const {old} *old, {new} *out);", names::migration(n)).unwrap();
    }
    for n in 0..plan.len() {
        code.push_str(&e.step(n, &mut checked)?);
    }
    if let Some(err) = e.prog.error.take() { return Err(internal(format!("migration code generation failed: {err}"))); }

    let (old, new) = e.c_pair(root);
    let func = e.label(root);
    let site = e.prog.site(&func, &no_span(), format!("migration of the state {}", e.old_label(root)));
    writeln!(code, "static void zorn_g_migrate(zorn_ctx_t *ctx, const void *old_state, void *new_state)\n{{").unwrap();
    writeln!(code, "    zorn_stack_check(ctx, {site}u);\n    zorn_safepoint(ctx, {site}u);").unwrap();
    writeln!(code, "    {}(ctx, (const {old} *)old_state, ({new} *)new_state);\n}}\n", names::migration(root)).unwrap();
    checked.push("zorn_g_migrate".into());

    let mut all = e.helper_protos;
    all.push_str(&prototypes);
    let mut body = e.helpers;
    body.push_str(&code);
    Ok(MigrationCode { prototypes: all, code: body, checked, from_hash: part.plan.from_state_hash.clone() })
}

impl<'s, 'p, 'a> Emitter<'s, 'p, 'a> {
    fn ct(&self) -> &'a CTypes<'a> { self.prog.ct }

    fn c_pair(&self, n: usize) -> (String, String) {
        let (old, new) = &self.space.steps[n];
        (self.ct().c(old), self.ct().c(new))
    }

    /// `Name#hash8` of the old side of entry `n`, as the patch author writes it.
    fn old_label(&self, n: usize) -> String {
        let s = &self.part.plan.plan[n];
        respell(&s.from_type, |ident, _| match self.part.base.types.get(ident) {
            Some(t) if named(t) => format!("{ident}#{}", &t.type_hash[..8]),
            _ => ident.into(),
        })
    }

    /// The function name of entry `n` in trap sites.
    fn label(&self, n: usize) -> String {
        let s = &self.part.plan.plan[n];
        match s.kind {
            MigrationKind::User => format!("migrate {} -> {}", self.old_label(n), s.to_type),
            _ => format!("derived migration of {}", s.to_type),
        }
    }

    fn site(&mut self, n: usize) -> u32 {
        let func = self.label(n);
        let what = format!("{} -> {}", self.old_label(n), self.part.plan.plan[n].to_type);
        self.prog.site(&func, &no_span(), what)
    }

    /// The plan entry converting the old spelling `from` to the new spelling `to`.
    fn child(&mut self, from: &str, to: &str) -> String {
        match self.by_pair.get(&(from, to)) {
            Some(&m) => names::migration(m),
            None => {
                self.prog.error.get_or_insert_with(|| format!("no plan entry converts {from} to {to}"));
                "zorn_m_missing".into()
            }
        }
    }

    fn step(&mut self, n: usize, checked: &mut Vec<String>) -> Result<String, CodegenError> {
        let step = &self.part.plan.plan[n];
        let (old_key, new_key) = self.space.steps[n].clone();
        let (old_c, new_c) = self.c_pair(n);
        let name = names::migration(n);
        let header = format!("/* {} */\nstatic void {name}(zorn_ctx_t *ctx, const {old_c} *old, {new_c} *out)\n{{\n", comment(&self.label(n)));
        let mut b = String::new();
        let base = &self.part.base.types;
        let old_layout = base.get(&step.from_type);
        let new_layout = self.ct().try_layout(&step.to_type);
        let shape = |what: &str| internal(format!("plan entry {n} ({what}) does not match the types {} -> {}", step.from_type, step.to_type));
        match step.kind {
            MigrationKind::User => {
                checked.push(name);
                return self.user(n);
            }
            MigrationKind::Identity => {
                if old_key != new_key { return Err(shape("identity")); }
                if self.ct().is_copy(&new_key) {
                    b.push_str("    *out = *old;\n");
                } else {
                    let f = self.clone_fn(&new_key, n);
                    writeln!(b, "    {f}(ctx, old, out);").unwrap();
                }
            }
            MigrationKind::Handle => b.push_str("    *out = *old;\n"),
            MigrationKind::DerivedStruct => {
                let (Some(a), Some(t)) = (old_layout, new_layout) else { return Err(shape("struct")) };
                for f in &t.fields {
                    let from = a.fields.iter().find(|x| x.name == f.name).ok_or_else(|| shape("struct field"))?;
                    let conv = self.child(&from.ty, &f.ty);
                    let m = names::field(&f.name);
                    writeln!(b, "    {conv}(ctx, &old->{m}, &out->{m});").unwrap();
                }
            }
            MigrationKind::DerivedEnum if new_layout.is_some_and(|t| t.kind == "payload_enum") => {
                // Variants map by name; the active payload is converted by its plan entry (§10.6.3).
                let (Some(a), Some(t)) = (old_layout, new_layout) else { return Err(shape("enum")) };
                let site = self.site(n);
                let tagged = a.kind == "payload_enum";
                writeln!(b, "    *out = ({new_c}){{0}};\n    switch ({}) {{", if tagged { "old->tag" } else { "*old" }).unwrap();
                for (i, v) in a.variants.iter().enumerate() {
                    let to = t.variants.iter().position(|x| x == v).ok_or_else(|| shape("enum variant"))?;
                    let tag = names::int_const("u32", to as i128).unwrap();
                    let from = a.fields.iter().find(|f| tagged && f.name == *v);
                    let into = t.fields.iter().find(|f| f.name == *v);
                    match (from, into) {
                        (None, None) => writeln!(b, "    case {i}u: out->tag = {tag}; break; /* {v} */").unwrap(),
                        (Some(from), Some(into)) => {
                            let conv = self.child(&from.ty, &into.ty);
                            writeln!(b, "    case {i}u: /* {v} */\n        {conv}(ctx, &old->payload.v{i}, &out->payload.v{to});\n        out->tag = {tag};\n        break;").unwrap();
                        }
                        _ => return Err(shape("enum payload")),
                    }
                }
                writeln!(b, "    default: zorn_trap(ctx, ZORN_TRAP_INVALID_STATE, {site}u);\n    }}").unwrap();
            }
            MigrationKind::DerivedEnum => {
                let (Some(a), Some(t)) = (old_layout, new_layout) else { return Err(shape("enum")) };
                let site = self.site(n);
                b.push_str("    switch (*old) {\n");
                for (i, v) in a.variants.iter().enumerate() {
                    let to = t.variants.iter().position(|x| x == v).ok_or_else(|| shape("enum variant"))?;
                    writeln!(b, "    case {i}u: *out = {}; break; /* {v} */", names::int_const("u32", to as i128).unwrap()).unwrap();
                }
                writeln!(b, "    default: zorn_trap(ctx, ZORN_TRAP_INVALID_STATE, {site}u);\n    }}").unwrap();
            }
            MigrationKind::Array => {
                let (Some(a), Some(t)) = (old_layout, new_layout) else { return Err(shape("array")) };
                let (Some(from), Some(to), Some(count)) = (a.elem.clone(), t.elem.clone(), t.count) else { return Err(shape("array")) };
                let conv = self.child(&from, &to);
                let site = self.site(n);
                writeln!(b, "    for (size_t i = 0; i < {count}u; i = zorn_wrapping_add_usize(i, 1u)) {{").unwrap();
                writeln!(b, "        zorn_safepoint(ctx, {site}u);\n        {conv}(ctx, &old->e[i], &out->e[i]);\n    }}").unwrap();
            }
            MigrationKind::Option => {
                let (Some(a), Some(t)) = (old_layout, new_layout) else { return Err(shape("option")) };
                let (Some(from), Some(to)) = (a.elem.clone(), t.elem.clone()) else { return Err(shape("option")) };
                let conv = self.child(&from, &to);
                let site = self.site(n);
                writeln!(b, "    *out = ({new_c}){{0}};").unwrap();
                writeln!(b, "    if (old->tag == 1u) {{\n        out->tag = 1;\n        {conv}(ctx, &old->value, &out->value);").unwrap();
                writeln!(b, "    }} else if (old->tag != 0u) {{\n        zorn_trap(ctx, ZORN_TRAP_INVALID_STATE, {site}u);\n    }}").unwrap();
            }
            MigrationKind::Arena => {
                let (Some(a), Some(t)) = (old_layout, new_layout) else { return Err(shape("arena")) };
                let (Some(from), Some(to)) = (a.elem.clone(), t.elem.clone()) else { return Err(shape("arena")) };
                let conv = self.child(&from, &to);
                let elem_new = self.ct().layout(&to);
                let old_elem_key = &self.space.steps[n].0;
                let old_elem_c = self.ct().c(self.ct().elem(old_elem_key));
                let new_elem_c = self.ct().c(&to);
                let site = self.site(n);
                writeln!(b, "    ctx->api->arena_clone_shape(ctx, old, out, {}u, {}u, {site}u);", elem_new.size, elem_new.align).unwrap();
                b.push_str(&slot_loop(site, &format!("{conv}(ctx, (const {old_elem_c} *)zorn_arena_slot(old, i), ({new_elem_c} *)zorn_arena_slot(out, i));")));
            }
            MigrationKind::Seq => {
                let (Some(a), Some(t)) = (old_layout, new_layout) else { return Err(shape("seq")) };
                let (Some(from), Some(to)) = (a.elem.as_deref(), t.elem.as_deref()) else { return Err(shape("seq")) };
                let conv = self.child(from, to);
                let old_elem_c = self.ct().c(self.ct().elem(&old_key));
                let new_elem_c = self.ct().c(to);
                b.push_str(&seq_loop(self.site(n), &old_elem_c, &new_elem_c, &format!("{conv}(ctx, src, dst);")));
            }
        }
        Ok(format!("{header}{b}}}\n\n"))
    }

    /// A deep copy of an owned type (an exact clone of every arena it contains). Copy types are
    /// assigned; owned structs and arrays are copied member by member.
    fn clone_fn(&mut self, key: &str, n: usize) -> String {
        if let Some(f) = self.clones.get(key) { return f.clone(); }
        let f = format!("zorn_g_clone{}", self.clones.len());
        self.clones.insert(key.into(), f.clone());
        let ct = self.ct();
        let t = ct.layout(key);
        let c = ct.c(key);
        let mut b = String::new();
        match t.kind.as_str() {
            "arena" => {
                let elem = ct.layout(ct.elem(key));
                let ec = ct.c(ct.elem(key));
                let site = self.site(n);
                writeln!(b, "    ctx->api->arena_clone_shape(ctx, old, out, {}u, {}u, {site}u);", elem.size, elem.align).unwrap();
                b.push_str(&slot_loop(site, &format!("*({ec} *)zorn_arena_slot(out, i) = *(const {ec} *)zorn_arena_slot(old, i);")));
            }
            "bytes" | "string" => {
                let site = self.site(n);
                writeln!(b, "    ctx->api->bytes_clone(ctx, old, out, {site}u);").unwrap();
            }
            "seq" => {
                let elem = ct.elem(key);
                let ec = ct.c(elem);
                let body = if ct.is_copy(elem) { "*dst = *src;".into() } else {
                    format!("{}(ctx, src, dst);", self.clone_fn(elem, n))
                };
                b.push_str(&seq_loop(self.site(n), &ec, &ec, &body));
            }
            "struct" => for field in &t.fields {
                let m = names::field(&field.name);
                if ct.is_copy(&field.ty) {
                    writeln!(b, "    out->{m} = old->{m};").unwrap();
                } else {
                    let g = self.clone_fn(&field.ty, n);
                    writeln!(b, "    {g}(ctx, &old->{m}, &out->{m});").unwrap();
                }
            },
            "payload_enum" => {
                // Deep-copy the active payload only; a Copy payload or a unit variant is assigned.
                let site = self.site(n);
                b.push_str("    switch (old->tag) {\n");
                for (i, f) in ct.payload_members(t) {
                    if ct.is_copy(&f.ty) { continue; }
                    let g = self.clone_fn(&f.ty, n);
                    writeln!(b, "    case {i}u:\n        *out = ({c}){{0}};\n        {g}(ctx, &old->payload.v{i}, &out->payload.v{i});\n        out->tag = old->tag;\n        break;").unwrap();
                }
                let count = t.variants.len();
                writeln!(b, "    default:\n        if (!(old->tag < {count}u)) zorn_trap(ctx, ZORN_TRAP_INVALID_STATE, {site}u);\n        *out = *old;\n    }}").unwrap();
            }
            "array" => {
                let g = self.clone_fn(ct.elem(key), n);
                let count = t.count.unwrap_or(0);
                let site = self.site(n);
                writeln!(b, "    for (size_t i = 0; i < {count}u; i = zorn_wrapping_add_usize(i, 1u)) {{").unwrap();
                writeln!(b, "        zorn_safepoint(ctx, {site}u);\n        {g}(ctx, &old->e[i], &out->e[i]);\n    }}").unwrap();
            }
            _ => b.push_str("    *out = *old;\n"),
        }
        writeln!(self.helper_protos, "static void {f}(zorn_ctx_t *ctx, const {c} *old, {c} *out);").unwrap();
        writeln!(self.helpers, "static void {f}(zorn_ctx_t *ctx, const {c} *old, {c} *out)\n{{\n{b}}}\n").unwrap();
        f
    }

    /// The lowered `migrate` body of a user entry.
    fn user(&mut self, n: usize) -> Result<String, CodegenError> {
        let index = self.part.bodies.iter().position(|b| b.plan_index == n)
            .ok_or_else(|| internal(format!("plan entry {n} has no checked migrate body")))?;
        let checked = &self.part.bodies[index].body;
        let PatchItemKind::Migrate { binding, body, .. } = &checked.decl.kind else {
            return Err(internal("a checked migrate body is not a migrate declaration"));
        };
        let mut slots = HashMap::new();
        zorn_ir::visit_block_exprs(body, |e: &Expr| { let k = slots.len(); slots.insert(e as *const Expr as usize, k); });
        let types = &self.space.body_types[index];
        if slots.len() != types.len() { return Err(internal("a migrate body's expression types do not match its expressions")); }
        let callees: BTreeMap<String, Callee> = self.prog.callees.clone();
        let func = self.label(n);
        // Qualified mentions in written types (a `let` annotation) carry the hash as written, possibly
        // abbreviated; the checker resolved each to the base type's full identity.
        let old_types = checked.old_types.iter().map(|(name, hash)| (name.clone(), base_type_key(self.prog.ct.table, name, hash))).collect();
        let conv = MigrationLowering { conversions: checked.conversions.clone(), field_conversions: checked.field_conversions.clone(),
            old_types };
        let (old_key, _) = self.space.steps[n].clone();
        let (old_c, new_c) = self.c_pair(n);
        let mut sub = Program { ct: self.prog.ct, source: self.part.patch_source, slots, expr_types: types, callees,
            sites: std::mem::take(&mut self.prog.sites), error: None };
        let what = sub.text(&checked.decl.span);
        let entry = sub.site(&func, &checked.decl.span, what);
        let text = FnLower::new(&mut sub, &func, &checked.drops).migration_body(&conv, binding, &old_key, body, entry);
        self.prog.sites = std::mem::take(&mut sub.sites);
        if let Some(err) = sub.error { return Err(internal(format!("cannot lower {func}: {err}"))); }
        let local = names::local(binding);
        Ok(format!("/* {} */\nstatic void {}(zorn_ctx_t *ctx, const {old_c} *{local}, {new_c} *zorn_ret)\n{{\n{text}}}\n\n",
            comment(&func), names::migration(n)))
    }
}

/// A loop over the slots `[0, old->high)` that runs `body` for each occupied one (odd generation),
/// with a safepoint on every back-edge. The slot bound and generations of `old` never change.
fn slot_loop(site: u32, body: &str) -> String {
    format!("    for (uint32_t i = 0; i < old->high; i = zorn_wrapping_add_u32(i, 1u)) {{\n        zorn_safepoint(ctx, {site}u);\n        \
        if (zorn_and_u32(old->gens[i], 1u) != 0u)\n            {body}\n    }}\n")
}

fn seq_loop(site: u32, from: &str, to: &str, body: &str) -> String {
    format!("    *out = (zorn_seq_t){{0}};\n    const size_t len = zorn_bytes_len(old);\n    \
        for (size_t i = 0; i < len; i = zorn_wrapping_add_usize(i, 1u)) {{\n        \
        zorn_safepoint(ctx, {site}u);\n        \
        const {from} *src = zorn_seq_at(ctx, old, i, sizeof({from}), {site}u);\n        \
        {to} *dst = zorn_seq_append(ctx, out, sizeof({to}), {site}u);\n        {body}\n    }}\n")
}

fn comment(s: &str) -> String { s.replace("*/", "* /").replace('?', " ") }

#[cfg(test)]
mod tests {
    use super::{PatchPart, TypeSpace, respell};
    use crate::types::CTypes;
    use zorn_check::MigrationPlan;
    use zorn_ir::{MigrationKind, MigrationStep, ProgramIr};

    fn program(source: &str) -> ProgramIr {
        let (ast, _) = zorn_syntax::parse_program(source, "t.zorn");
        let (mut ir, diags) = zorn_ir::lower(ast.unwrap());
        assert!(diags.is_empty(), "{diags:?}");
        let diags = zorn_check::check_program(&mut ir, zorn_check::Platform::base(), &zorn_check::Options { warnings: false });
        assert!(diags.iter().all(|d| d.severity != zorn_syntax::diag::Severity::Error), "{diags:?}");
        ir
    }

    /// Old and new identities are compared by full hash: a shared displayed prefix neither aliases
    /// two different types nor makes their C names collide.
    #[test]
    fn old_types_are_identified_by_full_hash() {
        let base = program("struct S { a: i64 }\nstruct R { s: S, arr: [S; 2], o: Option<S>, h: Handle<S> }\n\
            cell c { state: R; caps: []; }\n\
            fn c.init() -> R { return R { s: S { a: 1 }, arr: [S { a: 1 }; 2], o: None, h: h0() }; }\n\
            fn h0() -> Handle<S> { let mut a: Arena<S> = arena_new(); return arena_alloc(inout a, S { a: 0 }); }\n\
            fn c.step(inout r: R, dt: f64) -> void { }\n");
        let old_hash = base.types["S"].type_hash.clone();
        let plan = MigrationPlan { from_state_hash: base.types["R"].type_hash.clone(), to_state_hash: "0".repeat(64),
            plan: vec![MigrationStep { from_type: "R".into(), from: base.types["R"].type_hash.clone(), to_type: "R".into(),
                to: "0".repeat(64), kind: MigrationKind::DerivedStruct }] };
        let part = PatchPart { base: &base, plan: &plan, bodies: &[], patch_source: "" };

        // A new S whose hash shares the first eight digits with the old one.
        let mut new = base.types.clone();
        let flipped = if old_hash.ends_with('0') { '1' } else { '0' };
        new.get_mut("S").unwrap().type_hash = format!("{}{flipped}", &old_hash[..63]);
        new.get_mut("R").unwrap().type_hash = "f".repeat(64);
        let space = TypeSpace::new(&part, &new).unwrap();
        let old_key = format!("S#{old_hash}");
        assert!(space.extra.contains_key(&old_key), "{:?}", space.extra.keys());
        assert!(space.extra.contains_key(&format!("[S#{old_hash}; 2]")));
        assert!(space.extra.contains_key(&format!("Option<S#{old_hash}>")));
        // Handles are nominal: the old program's handle type is the new one.
        assert!(!space.extra.keys().any(|k| k.starts_with("Handle")), "{:?}", space.extra.keys());
        let ct = CTypes::with_extra(&new, &space.extra);
        assert_eq!(ct.c("S"), "zorn_t_S");
        assert_eq!(ct.c(&old_key), format!("zorn_o_S_{}", &old_hash[..8]));
        assert_ne!(ct.c(&format!("[S#{old_hash}; 2]")), ct.c("[S; 2]"));
        assert!(ct.declarations().contains(&format!("typedef struct zorn_o_S_{} {{", &old_hash[..8])));

        // The same full hash is the same type: no old declaration, one shared C type.
        let space = TypeSpace::new(&part, &base.types).unwrap();
        assert!(space.extra.is_empty(), "{:?}", space.extra.keys());
        assert!(space.proofs(&CTypes::new(&base.types)).contains("_Static_assert(sizeof(zorn_t_S) == 8, \"IDL sizeof mismatch: old S\");"));
    }

    #[test]
    fn respell_rewrites_names_with_and_without_hashes() {
        let mark = |n: &str, h: Option<&str>| match h { Some(h) => format!("{n}@{h}"), None => n.into() };
        assert_eq!(respell("[Option<S#abc123>; 2]", mark), "[Option<S@abc123>; 2]");
        // Handles are nominal: their element is kept, without a hash.
        assert_eq!(respell("[Option<Handle<P#abc123>>; 2]", mark), "[Option<Handle<P>>; 2]");
        assert_eq!(respell("Handle<Option<P#ab>>", |_, _| "X".into()), "Handle<Option<P>>");
        assert_eq!(respell("Arena<Particle>", |n, _| if n == "Particle" { "Particle#ff".into() } else { n.into() }), "Arena<Particle#ff>");
        assert_eq!(respell("[u8; 4]", |n, _| n.to_uppercase()), "[U8; 4]");
    }
}
