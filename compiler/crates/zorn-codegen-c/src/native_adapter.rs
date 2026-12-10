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
        out.push_str(r#"/* Opaque identity lives in the host, not this DSO, so a replacement
 * generation sees the same handles and the old image may stay loaded. */
static const zorn_native_handle_api_t *zn_handle_api;
ZORN_NATIVE_ADAPTER_EXPORT int zorn_native_handles_init(const zorn_native_handle_api_t *api)
{
    if (!api || api->abi_version != ZORN_NATIVE_HANDLE_ABI || api->size < sizeof(*api) ||
        !api->put || !api->get || !api->invalidate) return -1;
    zn_handle_api = api;
    return 0;
}
static __attribute__((unused)) void *zn_get(zorn_ctx_t *ctx, zorn_handle_t h, const char *type)
{
    if (!zn_handle_api) zorn_trap(ctx, ZORN_TRAP_INVALID_STATE, 0);
    return zn_handle_api->get(ctx, h, type);
}
static __attribute__((unused)) void zn_invalidate(zorn_ctx_t *ctx, zorn_handle_t h, const char *type)
{
    if (!zn_handle_api) zorn_trap(ctx, ZORN_TRAP_INVALID_STATE, 0);
    zn_handle_api->invalidate(ctx, h, type);
}
static __attribute__((unused)) zorn_handle_t zn_put(zorn_ctx_t *ctx, void *p, const char *type)
{
    if (!zn_handle_api) zorn_trap(ctx, ZORN_TRAP_INVALID_STATE, 0);
    return zn_handle_api->put(ctx, p, type);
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
    out.push_str("ZORN_NATIVE_ADAPTER_EXPORT uint32_t zorn_native_adapter_abi(void) { return ZORN_NATIVE_ADAPTER_ABI; }\n");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::{Platform, native_adapter};

    fn program(source: &str) -> zorn_ir::ProgramIr {
        let (ast, _) = zorn_syntax::parse_program(source, "t.zorn");
        let (mut ir, diags) = zorn_ir::lower(ast.unwrap());
        assert!(diags.is_empty(), "{diags:?}");
        let platform = Platform::with_native(&ir.ast).unwrap();
        let diags = zorn_check::check_program(&mut ir, &platform, &zorn_check::Options { warnings: false });
        assert!(diags.iter().all(|d| d.severity != zorn_syntax::diag::Severity::Error), "{diags:?}");
        ir
    }

    /// A reload-capable adapter keeps handle identity in the runtime table, so
    /// replacing the DSO cannot orphan a live handle or its nominal name.
    #[test]
    fn adapter_shares_runtime_handles_and_declares_reload_abi() {
        let ir = program("struct Thing { n: i32 }\n\
            extern \"C\" fn make_thing(x: i32) caps [native] -> Handle<Thing>;\n\
            extern \"C\" fn thing_n(h: Handle<Thing>) caps [native] -> i32;\n\
            extern \"C\" fn clear_thing(inout h: Handle<Thing>) caps [native] -> void;\n\
            if thing_n(make_thing(1)) != 1 { exit(1); }\n\
            println(\"ok\");\n");
        let adapter = native_adapter(&ir).unwrap();
        assert!(adapter.contains("uint32_t zorn_native_adapter_abi(void) { return ZORN_NATIVE_ADAPTER_ABI; }"));
        assert!(adapter.contains("zorn_native_handles_init"));
        assert!(adapter.contains("api->put(ctx, p, type)"));
        assert!(adapter.contains("zn_slots") == false);
        assert!(adapter.contains("zorn_native_adapter_abi"));
        assert!(!adapter.contains("zorn_native_handle_get("));
    }

    /// Adapter builds link with `-Wl,-z,defs`: the generated handle shims must
    /// take the host table at run time, not name runtime symbols at link time.
    #[test]
    fn generated_handle_adapter_links_without_runtime_symbols() {
        let ir = program("struct Thing { n: i32 }\n\
            extern \"C\" fn make_thing(x: i32) caps [native] -> Handle<Thing>;\n\
            extern \"C\" fn thing_n(h: Handle<Thing>) caps [native] -> i32;\n\
            extern \"C\" fn clear_thing(inout h: Handle<Thing>) caps [native] -> void;\n\
            if thing_n(make_thing(1)) != 1 { exit(1); }\n");
        let adapter = native_adapter(&ir).unwrap();
        let native = "#include <stdint.h>\nstruct Thing { int32_t n; };\n\
            struct Thing *make_thing(int32_t x) { static struct Thing t; t.n = x; return &t; }\n\
            int32_t thing_n(struct Thing *t) { return t ? t->n : -1; }\n\
            void clear_thing(struct Thing **t) { *t = 0; }\n";
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos();
        let dir = std::env::temp_dir().join(format!("zorn-adapter-link-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, contents) in [
            ("adapter.c", adapter.as_str()),
            ("native.c", native),
            ("zorn_platform.h", include_str!("../../../../runtime/include/zorn_platform.h")),
            ("zorn_rt.h", include_str!("../../../../runtime/include/zorn_rt.h")),
            ("zorn_json.h", include_str!("../../../../runtime/include/zorn_json.h")),
            ("zorn_callback.h", include_str!("../../../../runtime/include/zorn_callback.h")),
        ] {
            std::fs::write(dir.join(name), contents).unwrap();
        }
        let output = std::process::Command::new("cc")
            .args(["-std=c17", "-fPIC", "-shared", "-Wl,-z,defs", "-Wl,-z,now",
                   "-Werror=implicit-function-declaration", "-Werror=incompatible-pointer-types",
                   "-Werror=int-conversion", "-I"])
            .arg(&dir)
            .arg(dir.join("adapter.c"))
            .arg(dir.join("native.c"))
            .arg("-o").arg(dir.join("native-adapter.so"))
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    }
}
