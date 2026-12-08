//! C declarations of the program's types, their layout proofs, the reflection table, and the
//! destruction helpers of owned types (DESIGN.md §6 "Compile-Time Layout Proof", "Reflection
//! Tables"; §7.1).

use std::collections::{BTreeMap, BTreeSet, HashMap, hash_map::Entry};
use std::fmt::Write;

use zorn_ir::{TypeLayout, TypeTable};

use crate::names;

/// The C view of a type table. Types are indexed in table (name) order; that index is both the
/// reflection-table index and part of the C name of anonymous composites.
///
/// A migrating bundle also declares types outside the program's table (`extra`): the old types its
/// migration reads, keyed `Name#<full hash>` (ticket tk-c935fa), and composites that only migration
/// code spells. They are declared and proven like the program's types but are not reflected.
pub struct CTypes<'a> {
    pub table: &'a TypeTable,
    index: BTreeMap<&'a str, u32>,
    extra: Option<&'a TypeTable>,
    extra_index: BTreeMap<&'a str, u32>,
}

impl<'a> CTypes<'a> {
    pub fn new(table: &'a TypeTable) -> Self {
        let index = table.keys().enumerate().map(|(i, k)| (k.as_str(), i as u32)).collect();
        CTypes { table, index, extra: None, extra_index: BTreeMap::new() }
    }

    /// A view with additional declared, unreflected types; their keys must not occur in `table`.
    pub fn with_extra(table: &'a TypeTable, extra: &'a TypeTable) -> Self {
        let mut ct = Self::new(table);
        ct.extra_index = extra.keys().enumerate().map(|(i, k)| (k.as_str(), i as u32)).collect();
        ct.extra = Some(extra);
        ct
    }

    pub fn layout(&self, name: &str) -> &'a TypeLayout {
        self.try_layout(name).unwrap_or_else(|| panic!("type {name} has no layout"))
    }

    pub fn try_layout(&self, name: &str) -> Option<&'a TypeLayout> {
        self.table.get(name).or_else(|| self.extra?.get(name))
    }

    /// The reflection-table index of a type of the program.
    pub fn index(&self, name: &str) -> u32 { self.index[name] }

    /// A name unique among the generated helpers of a type, reflected or not.
    fn tag(&self, name: &str) -> String {
        match self.index.get(name) {
            Some(i) => i.to_string(),
            None => format!("x{}", self.extra_index[name]),
        }
    }

    /// The C spelling of a value of this type.
    pub fn c(&self, name: &str) -> String {
        if let Some(p) = names::primitive_c(name) { return p.into(); }
        let t = self.layout(name);
        match t.kind.as_str() {
            "struct" | "enum" | "payload_enum" => match name.split_once('#') {
                Some((base, hash)) => names::old_type_name(base, hash),
                None => names::type_name(name),
            },
            "handle" => "zorn_handle_t".into(),
            "arena" => "zorn_arena_t".into(),
            "seq" => "zorn_seq_t".into(),
            "bytes" | "string" => "zorn_bytes_t".into(),
            _ => format!("zorn_g_t{}", self.tag(name)),
        }
    }

    /// Whether the type is passed and returned as a C aggregate (by pointer for `in`, `inout` and
    /// results). Handles are 8-byte structs but behave as scalars.
    pub fn is_aggregate(&self, name: &str) -> bool {
        self.try_layout(name).is_some_and(|t| matches!(t.kind.as_str(), "struct" | "array" | "option" | "arena" | "seq" | "bytes" | "string" | "payload_enum"))
    }

    pub fn is_copy(&self, name: &str) -> bool { self.try_layout(name).is_none_or(|t| t.copy) }

    pub fn elem(&self, name: &str) -> &'a str { self.layout(name).elem.as_deref().expect("composite element") }

    /// Names in an order in which every type follows the types it contains by value.
    fn dependency_order(&self) -> Vec<&'a str> {
        fn visit<'a>(ct: &CTypes<'a>, name: &'a str, done: &mut BTreeSet<&'a str>, out: &mut Vec<&'a str>) {
            if !done.insert(name) { return; }
            let t = ct.layout(name);
            match t.kind.as_str() {
                "struct" | "payload_enum" => for f in &t.fields { visit(ct, ct.key(&f.ty), done, out); },
                "array" | "option" => visit(ct, ct.key(ct.elem(name)), done, out),
                _ => {}
            }
            out.push(name);
        }
        let mut done = BTreeSet::new();
        let mut out = Vec::new();
        for name in self.table.keys().chain(self.extra.into_iter().flat_map(|t| t.keys())) {
            visit(self, name, &mut done, &mut out);
        }
        out
    }

    fn key(&self, name: &str) -> &'a str {
        self.table.get_key_value(name).or_else(|| self.extra?.get_key_value(name)).map(|(k, _)| k.as_str())
            .unwrap_or_else(|| panic!("type {name} has no layout"))
    }

    /// Type definitions followed by the `_Static_assert` proof of every aggregate (§6).
    pub fn declarations(&self) -> String {
        let mut out = String::new();
        let mut asserts = String::new();
        for name in self.dependency_order() {
            let t = self.layout(name);
            let c = self.c(name);
            match t.kind.as_str() {
                "enum" => { writeln!(out, "typedef uint32_t {c}; /* enum {name} */").unwrap(); }
                "struct" => {
                    writeln!(out, "typedef struct {c} {{").unwrap();
                    for f in &t.fields { writeln!(out, "    {} {};", self.c(&f.ty), names::field(&f.name)).unwrap(); }
                    writeln!(out, "}} {c};").unwrap();
                }
                "array" => {
                    let count = t.count.expect("array count");
                    writeln!(out, "typedef struct {c} {{ {} e[{count}]; }} {c}; /* {name} */", self.c(self.elem(name))).unwrap();
                }
                "option" => {
                    writeln!(out, "typedef struct {c} {{ uint8_t tag; {} value; }} {c}; /* {name} */", self.c(self.elem(name))).unwrap();
                }
                "payload_enum" => {
                    // One union member `v<discriminant>` per payload variant (§10.6.3).
                    let members: Vec<String> = self.payload_members(t).map(|(i, f)| format!("{} v{i};", self.c(&f.ty))).collect();
                    writeln!(out, "typedef struct {c} {{ uint32_t tag; union {{ {} }} payload; }} {c}; /* {name} */", members.join(" ")).unwrap();
                }
                _ => continue,
            }
            if t.kind == "enum" {
                writeln!(asserts, "_Static_assert(sizeof({c}) == {} && _Alignof({c}) == {}, \"IDL layout mismatch: {}\");",
                    t.size, t.align, escape_msg(name)).unwrap();
                continue;
            }
            let label = escape_msg(name);
            writeln!(asserts, "_Static_assert(sizeof({c}) == {}, \"IDL sizeof mismatch: {label}\");", t.size).unwrap();
            writeln!(asserts, "_Static_assert(_Alignof({c}) == {}, \"IDL alignof mismatch: {label}\");", t.align).unwrap();
            let mut offset = |member: &str, at: u32, what: &str| {
                writeln!(asserts, "_Static_assert(offsetof({c}, {member}) == {at}, \"IDL offsetof mismatch: {label}{}\");",
                    escape_msg(what)).unwrap();
            };
            match t.kind.as_str() {
                "struct" => for f in &t.fields { offset(&names::field(&f.name), f.offset, &format!(".{}", f.name)); },
                "array" => offset("e", 0, "[0]"),
                "option" => {
                    offset("tag", 0, ".tag");
                    offset("value", t.payload_offset.expect("option payload"), ".value");
                }
                "payload_enum" => {
                    offset("tag", 0, ".tag");
                    offset("payload", t.payload_offset.expect("enum payload"), ".payload");
                }
                _ => {}
            }
        }
        out.push('\n');
        out.push_str(&asserts);
        out
    }

    /// The payload variants of a payload enum with their discriminants: union member `v<i>` has the
    /// payload type of field `f`.
    pub fn payload_members<'t>(&self, t: &'t TypeLayout) -> impl Iterator<Item = (usize, &'t zorn_ir::FieldLayout)> {
        t.variants.iter().enumerate().filter_map(|(i, v)| Some((i, t.fields.iter().find(|f| f.name == *v)?)))
    }

    /// The discriminant of a variant and, for a payload variant, its payload type.
    pub fn variant(&self, ty: &str, variant: &str) -> (u32, Option<&'a str>) {
        let t = self.layout(ty);
        let index = t.variants.iter().position(|v| v == variant).unwrap_or(0) as u32;
        (index, t.fields.iter().find(|f| t.kind == "payload_enum" && f.name == variant).map(|f| f.ty.as_str()))
    }

    /// The reflection table `zorn_g_types` and its field and variant arrays (§7.1).
    pub fn reflection(&self) -> String {
        Self::reflection_rows(self.table.iter().map(|(name, ty)| (name.as_str(), ty)), |name| self.index(name))
    }

    /// Reflect only the result and the types its descriptor refers to. The result is always row 0.
    pub(crate) fn result_reflection(&self, name: &str) -> (String, usize) {
        let mut pending = vec![self.key(name)];
        let mut rows = Vec::new();
        let mut index = HashMap::new();
        while let Some(name) = pending.pop() {
            if let Entry::Vacant(slot) = index.entry(name) {
                slot.insert(rows.len() as u32);
                let ty = self.layout(name);
                rows.push((name, ty));
                pending.extend(ty.elem.as_deref());
                pending.extend(ty.fields.iter().map(|f| f.ty.as_str()));
            }
        }
        let count = rows.len();
        (Self::reflection_rows(rows.into_iter(), |name| index[name]), count)
    }

    fn reflection_rows(types: impl Iterator<Item = (&'a str, &'a TypeLayout)>, index: impl Fn(&str) -> u32) -> String {
        let mut out = String::new();
        let mut rows = Vec::new();
        for (i, (name, t)) in types.enumerate() {
            let (kind, elem, count, payload) = match t.kind.as_str() {
                "primitive" => (primitive_kind(name), 0, 0, 0),
                "enum" => ("ZORN_K_ENUM", 0, t.variants.len() as u32, 0),
                "struct" => ("ZORN_K_STRUCT", 0, t.fields.len() as u32, 0),
                "array" => ("ZORN_K_ARRAY", index(t.elem.as_deref().unwrap()), t.count.unwrap_or(0), 0),
                "option" => ("ZORN_K_OPTION", index(t.elem.as_deref().unwrap()), 0, t.payload_offset.unwrap_or(0)),
                "handle" => ("ZORN_K_HANDLE", index(t.elem.as_deref().unwrap()), 0, 0),
                "arena" => ("ZORN_K_ARENA", index(t.elem.as_deref().unwrap()), 0, 0),
                "seq" => ("ZORN_K_SEQ", index(t.elem.as_deref().unwrap()), 0, 0),
                "bytes" => ("ZORN_K_BYTES", 0, 0, 0),
                "string" => ("ZORN_K_STRING", 0, 0, 0),
                "payload_enum" => ("ZORN_K_PAYLOAD_ENUM", 0, t.variants.len() as u32, t.payload_offset.unwrap_or(0)),
                other => panic!("unknown layout kind {other}"),
            };
            let mut fields = "NULL".to_string();
            let mut variants = "NULL".to_string();
            if t.kind == "struct" {
                fields = format!("zorn_g_fields{i}");
                writeln!(out, "static const zorn_field_desc_t {fields}[] = {{").unwrap();
                for f in &t.fields {
                    writeln!(out, "    {{{}, {}u, {}u}},", names::c_string(&f.name), index(&f.ty), f.offset).unwrap();
                }
                writeln!(out, "}};").unwrap();
            }
            if t.kind == "payload_enum" {
                // `count` entries indexed by discriminant; a unit variant has no payload type.
                fields = format!("zorn_g_fields{i}");
                let at = t.payload_offset.unwrap_or(0);
                writeln!(out, "static const zorn_field_desc_t {fields}[] = {{").unwrap();
                for v in &t.variants {
                    let ty = t.fields.iter().find(|f| f.name == *v).map_or("UINT32_MAX".to_string(), |f| format!("{}u", index(&f.ty)));
                    writeln!(out, "    {{{}, {ty}, {at}u}},", names::c_string(v)).unwrap();
                }
                writeln!(out, "}};").unwrap();
            }
            if matches!(t.kind.as_str(), "enum" | "payload_enum") {
                variants = format!("zorn_g_variants{i}");
                let list: Vec<_> = t.variants.iter().map(|v| names::c_string(v)).collect();
                writeln!(out, "static const char *const {variants}[] = {{{}}};", list.join(", ")).unwrap();
            }
            rows.push(format!("    {{{kind}, {}u, {}u, {}u, {}, \"{}\", {elem}u, {count}u, {payload}u, {fields}, {variants}}},",
                t.size, t.align, u32::from(t.copy), names::c_string(name), t.type_hash));
        }
        writeln!(out, "static const zorn_type_desc_t zorn_g_types[] = {{\n{}\n}};", rows.join("\n")).unwrap();
        out
    }

    /// Destruction helpers of owned composites. A sequence of Copy elements only frees its buffer.
    pub fn drop_helpers(&self, mut drop_site: impl FnMut(&str) -> u32) -> String {
        let mut protos = String::new();
        let mut out = String::new();
        for name in self.dependency_order() {
            let t = self.layout(name);
            if t.copy || !matches!(t.kind.as_str(), "struct" | "array" | "payload_enum" | "seq")
                || (t.kind == "seq" && self.is_copy(self.elem(name))) { continue; }
            let c = self.c(name);
            let f = self.drop_fn(name);
            writeln!(protos, "static void {f}(zorn_ctx_t *ctx, {c} *p);").unwrap();
            writeln!(out, "static void {f}(zorn_ctx_t *ctx, {c} *p)\n{{").unwrap();
            if t.kind == "struct" {
                for field in &t.fields {
                    if !self.is_copy(&field.ty) {
                        writeln!(out, "    {}", self.drop_stmt(&field.ty, &format!("p->{}", names::field(&field.name)))).unwrap();
                    }
                }
            } else if t.kind == "payload_enum" {
                // Only the active variant's payload is destroyed; inactive payload bytes are never read.
                writeln!(out, "    switch (p->tag) {{").unwrap();
                for (i, f) in self.payload_members(t).filter(|(_, f)| !self.is_copy(&f.ty)) {
                    writeln!(out, "    case {i}u: {} break;", self.drop_stmt(&f.ty, &format!("p->payload.v{i}"))).unwrap();
                }
                writeln!(out, "    default: break;
    }}").unwrap();
            } else if t.kind == "seq" {
                let elem = self.elem(name);
                let ec = self.c(elem);
                let site = drop_site(name);
                // Empty values require no service call, including on an older host.
                writeln!(out, "    if (p->data == NULL) return;").unwrap();
                // Detach before polling: after a trap, domain reclamation can free the whole old value.
                writeln!(out, "    zorn_seq_t old = *p;\n    *p = (zorn_seq_t){{0}};").unwrap();
                writeln!(out, "    const size_t len = zorn_bytes_len(&old);").unwrap();
                writeln!(out, "    for (size_t i = 0; i < len; i = zorn_wrapping_add_usize(i, 1u)) {{").unwrap();
                writeln!(out, "        zorn_safepoint(ctx, {site}u);").unwrap();
                writeln!(out, "        {ec} *item = zorn_seq_at(ctx, &old, i, sizeof({ec}), {site}u);").unwrap();
                writeln!(out, "        {}\n    }}", self.drop_stmt(elem, "*item")).unwrap();
                writeln!(out, "    ctx->api->bytes_destroy(ctx, &old);").unwrap();
            } else {
                let count = t.count.expect("array count");
                let site = drop_site(name);
                writeln!(out, "    for (size_t i = 0; i < {count}u; i = zorn_wrapping_add_usize(i, 1u)) {{").unwrap();
                writeln!(out, "        zorn_safepoint(ctx, {site}u);").unwrap();
                writeln!(out, "        {}\n    }}", self.drop_stmt(self.elem(name), "p->e[i]")).unwrap();
            }
            writeln!(out, "}}\n").unwrap();
        }
        protos.push('\n');
        protos.push_str(&out);
        protos
    }

    fn drop_fn(&self, name: &str) -> String { format!("zorn_g_drop{}", self.tag(name)) }

    /// A statement that destroys the owned value at lvalue `lv`.
    pub fn drop_stmt(&self, name: &str, lv: &str) -> String {
        let kind = self.layout(name).kind.as_str();
        if kind == "arena" {
            format!("ctx->api->arena_destroy(ctx, &({lv}));")
        } else if matches!(kind, "bytes" | "string") {
            format!("ctx->api->bytes_destroy(ctx, &({lv}));")
        } else if kind == "seq" && self.is_copy(self.elem(name)) {
            format!("if (({lv}).data != NULL) ctx->api->bytes_destroy(ctx, &({lv}));")
        } else {
            format!("{}(ctx, &({lv}));", self.drop_fn(name))
        }
    }
}

fn primitive_kind(name: &str) -> &'static str {
    match name {
        "bool" => "ZORN_K_BOOL", "i8" => "ZORN_K_I8", "i16" => "ZORN_K_I16", "i32" => "ZORN_K_I32", "i64" => "ZORN_K_I64",
        "u8" => "ZORN_K_U8", "u16" => "ZORN_K_U16", "u32" => "ZORN_K_U32", "u64" => "ZORN_K_U64", "usize" => "ZORN_K_USIZE",
        "f32" => "ZORN_K_F32", "f64" => "ZORN_K_F64",
        other => panic!("unknown primitive {other}"),
    }
}

/// Text inside the message of a `_Static_assert`; type names contain no quotes or backslashes, but
/// a `?` could form a trigraph.
fn escape_msg(s: &str) -> String { s.replace('?', "\\077") }
