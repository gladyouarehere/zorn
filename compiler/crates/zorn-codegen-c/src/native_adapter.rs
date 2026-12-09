use std::{collections::BTreeSet, fmt::Write};

use zorn_check::Platform;
use zorn_ir::{ProgramIr, signature, type_name};
use zorn_syntax::{FileKind, ItemKind, Mode, Primitive, TypeKind};

fn scalar(p: Primitive) -> &'static str {
    match p {
        Primitive::Bool => "bool", Primitive::I8 => "int8_t", Primitive::I16 => "int16_t",
        Primitive::I32 => "int32_t", Primitive::I64 => "int64_t", Primitive::U8 => "uint8_t",
        Primitive::U16 => "uint16_t", Primitive::U32 => "uint32_t", Primitive::U64 => "uint64_t",
        Primitive::Usize => "size_t", Primitive::F32 => "float", Primitive::F64 => "double",
    }
}

fn nominal(ty: &TypeKind) -> Option<&str> {
    match ty { TypeKind::Handle(t) => match &t.kind { TypeKind::Named(n) => Some(&n.name), _ => None }, _ => None }
}

fn native_c(ty: &TypeKind) -> String {
    match ty {
        TypeKind::Primitive(p) => scalar(*p).into(),
        _ => format!("struct {} *", nominal(ty).expect("validated handle").replace("::", "__")),
    }
}

fn abi_c(ty: &TypeKind) -> String {
    match ty { TypeKind::Primitive(p) => scalar(*p).into(), _ => "zorn_handle_t".into() }
}

/// Produce the separately loaded trusted C adapter for a verified native program.
pub fn native_adapter(ir: &ProgramIr) -> Result<String, String> {
    Platform::with_native(&ir.ast)?;
    let FileKind::Program(items) = &ir.ast.kind else { return Err("expected a program".into()) };
    let externs: Vec<_> = items.iter().filter_map(|item| match &item.kind {
        ItemKind::Extern(e) if matches!(e.signature.caps.as_deref(), Some([cap]) if cap == "native") => Some(e),
        _ => None,
    }).collect();
    let mut out = String::from("#include \"zorn_platform.h\"\n");
    let mut nominals = BTreeSet::new();
    for ext in &externs {
        for ty in ext.signature.params.iter().map(|p| &p.ty.kind).chain(ext.signature.ret.iter().map(|t| &t.kind)) {
            if let Some(n) = nominal(ty) { nominals.insert(n); }
        }
    }
    if !nominals.is_empty() {
        out.push_str(r#"#include <string.h>

/* The table owns identities, not the native objects. Providers must clear or replace
 * an inout pointer when they destroy it; a borrowed pointer must remain alive. */
#define ZN_LIMIT 4096u
#define ZN_BASE UINT32_C(0x40000000)
typedef struct { void *ptr; const char *type; uint32_t gen; bool live; } zn_slot;
static zn_slot zn_slots[ZN_LIMIT];
static atomic_flag zn_lock = ATOMIC_FLAG_INIT;
static void zn_enter(zorn_ctx_t *ctx) {
    for (unsigned i = 0; i < 10000; ++i)
        if (!atomic_flag_test_and_set_explicit(&zn_lock, memory_order_acquire)) return;
    zorn_trap(ctx, ZORN_TRAP_INVALID_STATE, 0);
}
static void zn_leave(void) { atomic_flag_clear_explicit(&zn_lock, memory_order_release); }
static __attribute__((unused)) void *zn_get(zorn_ctx_t *ctx, zorn_handle_t h, const char *type) {
    if (!h.index && !h.gen) return NULL;
    void *p = NULL;
    zn_enter(ctx);
    uint32_t i = h.index - ZN_BASE;
    if (i < ZN_LIMIT && zn_slots[i].live && zn_slots[i].gen == h.gen && !strcmp(zn_slots[i].type, type)) p = zn_slots[i].ptr;
    zn_leave();
    if (!p) zorn_trap(ctx, ZORN_TRAP_STALE_HANDLE, 0);
    return p;
}
static __attribute__((unused)) void zn_invalidate(zorn_ctx_t *ctx, zorn_handle_t h, const char *type) {
    zn_enter(ctx);
    uint32_t i = h.index - ZN_BASE;
    if (i < ZN_LIMIT && zn_slots[i].live && zn_slots[i].gen == h.gen && !strcmp(zn_slots[i].type, type)) zn_slots[i].live = false;
    zn_leave();
}
static __attribute__((unused)) zorn_handle_t zn_put(zorn_ctx_t *ctx, void *p, const char *type) {
    if (!p) return (zorn_handle_t){0};
    zorn_handle_t h = {0};
    bool wrong_type = false;
    zn_enter(ctx);
    for (uint32_t i = 0; i < ZN_LIMIT; ++i)
        if (zn_slots[i].live && zn_slots[i].ptr == p) {
            if (strcmp(zn_slots[i].type, type)) wrong_type = true;
            else h = (zorn_handle_t){ZN_BASE + i, zn_slots[i].gen};
            break;
        }
    if (!wrong_type && !h.gen) for (uint32_t i = 0; i < ZN_LIMIT; ++i)
        if (!zn_slots[i].live && zn_slots[i].gen != UINT32_MAX) {
            zn_slots[i].ptr = p; zn_slots[i].type = type; zn_slots[i].live = true; ++zn_slots[i].gen;
            h = (zorn_handle_t){ZN_BASE + i, zn_slots[i].gen}; break;
        }
    zn_leave();
    if (wrong_type) zorn_trap(ctx, ZORN_TRAP_INVALID_STATE, 0);
    if (!h.gen) zorn_trap(ctx, ZORN_TRAP_OOM, 0);
    return h;
}
"#);
    }
    // Distinct Zorn names must not become the same C tag.
    let mut tags = BTreeSet::new();
    for n in nominals {
        let tag = n.replace("::", "__");
        if !tags.insert(tag.clone()) { return Err(format!("native nominal C tag collision: {n}")); }
        writeln!(out, "struct {tag};").unwrap();
    }
    for (i, ext) in externs.iter().enumerate() {
        let sig = &ext.signature;
        let native_ret = sig.ret.as_ref().map_or_else(|| "void".into(), |t| native_c(&t.kind));
        let abi_ret = sig.ret.as_ref().map_or_else(|| "void".into(), |t| abi_c(&t.kind));
        let native_params = sig.params.iter().map(|p| match &p.ty.kind {
            TypeKind::Str => "const char *, size_t".into(),
            TypeKind::Bytes if p.mode == Mode::In => "const uint8_t *, size_t".into(),
            TypeKind::Bytes => "uint8_t *, size_t".into(),
            ty => format!("{}{}", native_c(ty), if p.mode == Mode::InOut { " *" } else { "" }),
        }).collect::<Vec<_>>();
        writeln!(out, "extern {native_ret} zn_fn_{i}({}) __asm__(\"{}\");", if native_params.is_empty() { "void".into() } else { native_params.join(", ") }, sig.name.name).unwrap();
        write!(out, "static {abi_ret} zn_wrap_{i}(zorn_ctx_t *ctx").unwrap();
        for (j, p) in sig.params.iter().enumerate() {
            let ty = match &p.ty.kind {
                TypeKind::Str => "zorn_str_t".into(),
                TypeKind::Bytes if p.mode == Mode::In => "const zorn_bytes_t *".into(),
                TypeKind::Bytes => "zorn_bytes_t *".into(),
                ty => format!("{}{}", abi_c(ty), if p.mode == Mode::InOut { " *" } else { "" }),
            };
            write!(out, ", {ty} a{j}").unwrap();
        }
        out.push_str(") {\n    (void)ctx;\n");
        for (j, p) in sig.params.iter().enumerate() {
            if let Some(n) = nominal(&p.ty.kind) {
                let a = if p.mode == Mode::InOut { format!("*a{j}") } else { format!("a{j}") };
                writeln!(out, "    {} p{j} = zn_get(ctx, {a}, \"{n}\");", native_c(&p.ty.kind)).unwrap();
                if p.mode == Mode::InOut { writeln!(out, "    uintptr_t old{j} = (uintptr_t)p{j};").unwrap(); }
            }
        }
        let args = sig.params.iter().enumerate().map(|(j, p)| match &p.ty.kind {
            TypeKind::Str => format!("a{j}.ptr, a{j}.len"),
            TypeKind::Bytes => format!("a{j}->data, (size_t)a{j}->len"),
            TypeKind::Handle(_) => format!("{}p{j}", if p.mode == Mode::InOut { "&" } else { "" }),
            _ => format!("a{j}"),
        }).collect::<Vec<_>>().join(", ");
        if sig.ret.is_some() { writeln!(out, "    {native_ret} result = zn_fn_{i}({args});").unwrap(); }
        else { writeln!(out, "    zn_fn_{i}({args});").unwrap(); }
        // Invalidate all old identities before publishing any replacements (e.g. a swap).
        for (j, p) in sig.params.iter().enumerate().filter(|(_, p)| p.mode == Mode::InOut) {
            if let Some(n) = nominal(&p.ty.kind) {
                writeln!(out, "    if ((uintptr_t)p{j} != old{j}) zn_invalidate(ctx, *a{j}, \"{n}\");").unwrap();
            }
        }
        for (j, p) in sig.params.iter().enumerate().filter(|(_, p)| p.mode == Mode::InOut) {
            if let Some(n) = nominal(&p.ty.kind) {
                writeln!(out, "    if ((uintptr_t)p{j} != old{j}) *a{j} = zn_put(ctx, p{j}, \"{n}\");").unwrap();
            }
        }
        if let Some(ret) = &sig.ret {
            if let Some(n) = nominal(&ret.kind) { writeln!(out, "    return zn_put(ctx, result, \"{n}\");").unwrap(); }
            else { out.push_str("    return result;\n"); }
        }
        out.push_str("}\n");
        if !sig.params.is_empty() {
            writeln!(out, "static const zorn_platform_param_t zn_params_{i}[] = {{").unwrap();
            for p in &sig.params {
                let mode = match p.mode { Mode::In => "in", Mode::InOut => "inout", _ => "value" };
                writeln!(out, "    {{\"{mode}\", \"{}\"}},", type_name(&p.ty)).unwrap();
            }
            out.push_str("    {NULL, NULL}\n};\n");
        }
    }
    if !externs.is_empty() {
        out.push_str("static const zorn_platform_import_t zn_imports[] = {\n");
        for (i, ext) in externs.iter().enumerate() {
            let sig = &ext.signature;
            writeln!(out, "    {{\"{}\", \"{}\", \"native\", (zorn_fnptr_t)zn_wrap_{i}, \"\", {}, \"{}\", false}},", sig.name.name, signature(sig), if sig.params.is_empty() { "NULL".into() } else { format!("zn_params_{i}") }, sig.ret.as_ref().map_or_else(|| "void".into(), type_name)).unwrap();
        }
        out.push_str("};\n");
    }
    writeln!(out, "const zorn_platform_import_t *zorn_native_imports_v1(size_t *count) {{ *count = {}; return {}; }}", externs.len(), if externs.is_empty() { "NULL" } else { "zn_imports" }).unwrap();
    Ok(out)
}
