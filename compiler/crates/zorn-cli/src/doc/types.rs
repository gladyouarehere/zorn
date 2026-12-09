//! The type inventory behind `zorn doc types`: every built-in type, the declared type forms and
//! the public types of the standard library, grouped, with width or range, size, ownership and
//! restrictions. Sizes, alignment and copyability come from the compiler's layout pass
//! (`zorn_ir::layouts`) over a probe program and over the composed standard library; the
//! restrictions are hand-written per type.

use std::sync::OnceLock;

use serde_json::{Value, json};
use zorn_ir::TypeTable;
use zorn_syntax::{Primitive, parse_program};

use super::api;

/// One row of the inventory.
#[derive(Debug, Clone)]
pub struct TypeRow {
    pub group: &'static str,
    pub spelling: String,
    /// Value range or capacity, empty when it has none worth stating.
    pub range: String,
    /// Size and alignment in bytes when they do not depend on a type argument.
    pub size: Option<u32>,
    pub align: Option<u32>,
    /// `copy`, `owned`, `copy-if-elements` (copyable exactly when its elements, fields or
    /// payloads are) or `literal` (`str`: a literal that cannot be stored).
    pub ownership: &'static str,
    pub summary: String,
    pub restrictions: Vec<String>,
    pub topic: &'static str,
}

impl TypeRow {
    pub fn json(&self) -> Value {
        json!({"group": self.group, "spelling": self.spelling, "range": self.range, "size": self.size, "align": self.align,
            "ownership": self.ownership, "summary": self.summary, "restrictions": self.restrictions, "topic": self.topic})
    }
}

/// The groups, in display order: id and title.
pub const GROUPS: &[(&str, &str)] = &[
    ("integer", "Integers"),
    ("float", "Floating point"),
    ("bool", "Boolean"),
    ("text", "Text and bytes"),
    ("container", "Containers and handles"),
    ("declared", "Declared types"),
    ("stdlib", "Standard library types"),
];

/// Rules that hold for every type, shown after the rows.
pub const GENERAL: &[&str] = &[
    "Borrows (`in`, `inout`) exist only as parameters: they are never stored, returned or captured (`E_BORROW_ESCAPE`); there are no reference or pointer types (`E_NO_REFERENCE_TYPES`).",
    "An owned value is passed with `in`, `inout` or `move`, never by value (`E_NOT_COPY`), and is destroyed at scope exit; there is no garbage collector and no manual free.",
    "There are no implicit conversions between types: `cast<T>(e)` converts with a range check, `truncate<T>(e)` keeps the low bits of an integer.",
    "Cell state holds values only: no pointers, borrows or `str`.",
];

const PROBE: &str = "struct DocProbe { b: bool, s8: i8, s16: i16, s32: i32, s64: i64, n8: u8, n16: u16, n32: u32, n64: u64, \
    size: usize, r32: f32, r64: f64, s: String, y: Bytes, q1: Seq<u8>, q8: Seq<f64>, a1: Arena<u8>, a8: Arena<f64>, \
    h1: Handle<u8>, h8: Handle<f64>, o1: Option<u8>, o8: Option<f64>, x: [u8; 4], c: DocColor, p: DocShape, t: DocPoint }\n\
    enum DocColor { Red, Green }\nenum DocShape { Dot, Circle(f64) }\nstruct DocPoint { x: f64, y: f64 }\n";

fn probe_layouts() -> TypeTable {
    let (program, diagnostics) = parse_program(PROBE, "doc-types.zorn");
    let program = program.unwrap_or_else(|| panic!("type probe does not parse: {diagnostics:?}"));
    let mut diagnostics = Vec::new();
    let table = zorn_ir::layouts(&program, &mut diagnostics);
    assert!(diagnostics.is_empty(), "type probe does not lay out: {diagnostics:?}");
    table
}

fn range(p: Primitive) -> String {
    let bits = p.bits();
    if p == Primitive::Bool { "true or false".into() }
    else if p == Primitive::F32 { "IEEE-754 binary32: about ±3.4e38, 24-bit significand".into() }
    else if p == Primitive::F64 { "IEEE-754 binary64: about ±1.8e308, 53-bit significand".into() }
    else if p.is_signed() { format!("{} to {}", -(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1) }
    else { format!("0 to {}", (1u128 << bits) - 1) }
}

fn strings(items: &[&str]) -> Vec<String> { items.iter().map(|s| s.to_string()).collect() }

/// Every row, in group order.
pub fn rows() -> &'static [TypeRow] {
    static ROWS: OnceLock<Vec<TypeRow>> = OnceLock::new();
    ROWS.get_or_init(build)
}

fn build() -> Vec<TypeRow> {
    let table = probe_layouts();
    let layout = |name: &str| table.get(name).unwrap_or_else(|| panic!("no layout for {name}"));
    // Size and alignment of a generic type, when two instantiations agree.
    let fixed = |a: &str, b: &str| {
        let (x, y) = (layout(a), layout(b));
        if (x.size, x.align) == (y.size, y.align) { (Some(x.size), Some(x.align)) } else { (None, None) }
    };
    let mut rows = Vec::new();
    for p in Primitive::ALL {
        let l = layout(p.spelling());
        let (group, summary, restrictions, topic) = if p.is_integer() {
            let kind = if p.is_signed() { "signed" } else { "unsigned" };
            let mut r = strings(&[
                "Arithmetic is checked: overflow traps (`TRAP_INT_OVERFLOW`); `wrapping_add`, `wrapping_sub` and `wrapping_mul` wrap instead.",
            ]);
            r.push(format!("Literal suffix: `7{}`; an unsuffixed literal takes the expected type, else `i64`.", p.spelling()));
            let summary = if p == Primitive::Usize { "Unsigned 64-bit integer for lengths, indices and counts.".to_string() }
                else { format!("{} {}-bit integer.", if kind == "signed" { "Signed" } else { "Unsigned" }, p.bits()) };
            ("integer", summary, r, "scalars")
        } else if p.is_float() {
            let r = strings(&["Never traps: NaN and infinities propagate.",
                "An unsuffixed float literal is `f64`; `cast<i64>(x)` truncates toward zero and traps if out of range (`TRAP_CAST_RANGE`)."]);
            ("float", format!("{}-bit floating-point number.", p.bits()), r, "scalars")
        } else {
            let r = strings(&["No truthiness: conditions take a `bool`; write `n != 0`.",
                "`cast<u8>(b)` gives 0 or 1; there is no integer-to-bool cast."]);
            ("bool", "Boolean.".to_string(), r, "scalars")
        };
        rows.push(TypeRow { group, spelling: p.spelling().into(), range: range(p), size: Some(l.size), align: Some(l.align),
            ownership: if l.copy { "copy" } else { "owned" }, summary, restrictions, topic });
    }
    rows.push(TypeRow { group: "text", spelling: "str".into(), range: String::new(), size: None, align: None, ownership: "literal",
        summary: "A string literal such as \"hi\".".into(),
        restrictions: strings(&["Cannot be stored in a binding, field, element or state (`E_STR_NOT_STORABLE`); pass the literal to `println`, `string_from`, `string_push_str` or an `in str` native parameter."]),
        topic: "string" });
    for (name, summary, restrictions, topic) in [
        ("String", "Owned, always valid UTF-8 text; offsets are byte offsets.",
            &["Compare with `string_eq` and `string_cmp`; build with the `string_*` built-ins (`zorn doc functions string_`).",
              "At most 4294967295 bytes."][..], "string"),
        ("Bytes", "Owned, growable byte buffer without terminator or encoding.",
            &["Program arguments (`arg(i)`) and I/O buffers are `Bytes`; `string_push_utf8` turns valid UTF-8 into a `String`.",
              "At most 4294967295 bytes."][..], "bytes"),
    ] {
        let l = layout(name);
        rows.push(TypeRow { group: "text", spelling: name.into(), range: String::new(), size: Some(l.size), align: Some(l.align),
            ownership: if l.copy { "copy" } else { "owned" }, summary: summary.into(), restrictions: strings(restrictions), topic });
    }
    let generic = |spelling: &str, a: &str, b: &str, summary: &str, restrictions: &[&str], topic: &'static str| {
        let (size, align) = fixed(a, b);
        let (la, lb) = (layout(a), layout(b));
        let ownership = match (la.copy, lb.copy) { (true, true) => "copy", (false, false) => "owned", _ => "copy-if-elements" };
        TypeRow { group: "container", spelling: spelling.into(), range: String::new(), size, align, ownership,
            summary: summary.into(), restrictions: strings(restrictions), topic }
    };
    rows.push(generic("Seq<T>", "Seq<u8>", "Seq<f64>", "Owned, growable sequence of `T` in insertion order.",
        &["Always owned, even when `T` is copyable.", "Annotate the binding: `let mut s: Seq<i64> = seq_new();` (`E_TYPE_ANNOTATION_NEEDED`).",
          "`seq_get` copies a copyable element; use an owned element in place as `s[i]`."], "seq"));
    rows.push(generic("Arena<T>", "Arena<u8>", "Arena<f64>", "Owned slot storage for graphs, trees and pools, addressed by `Handle<T>`.",
        &["`T` must be copyable (`E_ARENA_ELEM_NOT_COPY`).", "`a[h]` reads or writes an element in place; a freed handle traps (`TRAP_STALE_HANDLE`)."], "arena"));
    rows.push(generic("Handle<T>", "Handle<u8>", "Handle<f64>", "Copyable, generation-checked reference to a slot of an `Arena<T>`; not a pointer.",
        &["Use `Option<Handle<T>>` for an optional link.", "In trusted native bindings `Handle<CVoid>` and `Handle<Name>` are C pointers (`zorn doc native`)."], "arena"));
    rows.push(generic("Option<T>", "Option<u8>", "Option<f64>", "`Some(v)` or `None`.",
        &["`T` must be copyable (`E_OPTION_ELEM_NOT_COPY`).", "`None` needs an expected type; inspect with `match`, `unwrap_or` or `is_some`."], "option"));
    let array = layout("[u8; 4]");
    rows.push(TypeRow { group: "container", spelling: "[T; N]".into(), range: "N >= 1 elements".into(), size: None, align: None,
        ownership: if array.copy { "copy-if-elements" } else { "owned" },
        summary: "Fixed-length array, stored inline.".into(),
        restrictions: strings(&["`N` is at least 1 (`E_ARRAY_LEN_ZERO`); indexing traps out of range (`TRAP_INDEX_OOB`).",
            "Literals `[e; N]` or `[e; _]`; `a.len` is `N`."]), topic: "array" });
    let point = layout("DocPoint");
    rows.push(TypeRow { group: "declared", spelling: "struct Name { field: T, ... }".into(), range: String::new(), size: None, align: None,
        ownership: if point.copy { "copy-if-elements" } else { "owned" },
        summary: "A record with named fields.".into(),
        restrictions: strings(&["Copyable when every field is; owned otherwise.", "At least one field (`E_EMPTY_STRUCT`); no methods: write functions that take `in`/`inout` parameters."]),
        topic: "struct" });
    let color = layout("DocColor");
    rows.push(TypeRow { group: "declared", spelling: "enum Name { A, B }".into(), range: "a u32 discriminant".into(), size: Some(color.size), align: Some(color.align),
        ownership: if color.copy { "copy" } else { "owned" },
        summary: "A C-like enum.".into(),
        restrictions: strings(&["Compare with `==`; convert with `cast<u32>(e)` and `cast<Name>(n)` (`TRAP_CAST_RANGE` for an unknown value)."]),
        topic: "enum" });
    let shape = layout("DocShape");
    rows.push(TypeRow { group: "declared", spelling: "enum Name { A, B(T) }".into(), range: String::new(), size: None, align: None,
        ownership: if shape.copy { "copy-if-elements" } else { "owned" },
        summary: "An enum whose variants may carry one payload value.".into(),
        restrictions: strings(&["Copyable when every payload is; inspect with `match`."]), topic: "enum" });
    let lib = api::stdlib();
    for t in &lib.types {
        let program = lib.programs.iter().find(|(m, _, _)| *m == t.manifest).map(|(_, _, p)| p);
        let mut diagnostics = Vec::new();
        let layouts = program.map(|p| zorn_ir::layouts(p, &mut diagnostics));
        let l = layouts.as_ref().and_then(|table| table.get(&t.name));
        let members = t.members.iter().map(|(n, ty)| if ty.is_empty() { n.clone() } else if t.kind == "struct" { format!("{n}: {ty}") } else { format!("{n}({ty})") })
            .collect::<Vec<_>>().join(", ");
        let summary = if t.summary.is_empty() { format!("{} {} {{ {members} }}", t.kind, t.name) } else { format!("{} {} {{ {members} }}. {}", t.kind, t.name, t.summary) };
        rows.push(TypeRow { group: "stdlib", spelling: t.name.clone(), range: String::new(), size: l.map(|l| l.size), align: l.map(|l| l.align),
            ownership: match l { Some(l) if l.copy => "copy", Some(_) => "owned", None => "copy-if-elements" },
            summary,
            restrictions: vec![format!("`import {};` with `\"libraries\":[\"{}\"]` in the manifest (`zorn doc map`).", t.library, t.manifest)],
            topic: "map" });
    }
    rows
}

/// The rows whose spelling, group or topic matches `filter` (case-insensitive), exact
/// spellings first, otherwise in inventory order.
pub fn matching(filter: Option<&str>) -> Vec<&'static TypeRow> {
    let Some(q) = filter.map(|f| f.trim().to_ascii_lowercase()).filter(|f| !f.is_empty()) else { return rows().iter().collect() };
    let mut hits: Vec<(u8, usize, &TypeRow)> = rows().iter().enumerate().filter_map(|(i, r)| {
        let spelling = r.spelling.to_ascii_lowercase();
        let head = spelling.split(['<', ' ', '[']).next().unwrap_or("").to_string();
        let rank = if spelling == q || head == q { 0 }
            else if spelling.starts_with(&q) { 1 }
            else if spelling.contains(&q) { 2 }
            else if r.group == q || r.topic == q { 3 }
            else { return None };
        Some((rank, i, r))
    }).collect();
    hits.sort_by_key(|(rank, i, _)| (*rank, *i));
    hits.into_iter().map(|(_, _, r)| r).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_come_from_compiler_layouts() {
        let find = |s: &str| rows().iter().find(|r| r.spelling == s).unwrap_or_else(|| panic!("no row {s}"));
        assert_eq!((find("i32").size, find("i32").range.as_str()), (Some(4), "-2147483648 to 2147483647"));
        assert_eq!(find("u64").range, "0 to 18446744073709551615");
        assert_eq!(find("usize").size, Some(8));
        assert_eq!(find("String").ownership, "owned");
        assert_eq!(find("Seq<T>").ownership, "owned");
        assert_eq!(find("Handle<T>").ownership, "copy");
        assert_eq!(find("Option<T>").size, None, "Option's size depends on T");
        assert_eq!(find("str").ownership, "literal");
        assert!(rows().iter().any(|r| r.spelling == "textmap::Map"), "stdlib types are listed");
        for r in rows() {
            assert!(GROUPS.iter().any(|(g, _)| *g == r.group), "{}: group {}", r.spelling, r.group);
        }
        assert_eq!(matching(Some("i32"))[0].spelling, "i32");
        assert_eq!(matching(Some("seq"))[0].spelling, "Seq<T>");
        assert!(matching(Some("nothing-like-this")).is_empty());
    }
}
