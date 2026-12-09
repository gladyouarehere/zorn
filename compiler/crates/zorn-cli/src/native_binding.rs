//! Lower operator-selected binding modules to C, leaving header type checking to the C compiler.
use std::fmt::Write;
use zorn_syntax::{Arg, AssignOp, BinaryOp, Block, Else, Expr, ExprKind, FileKind, ForIter, ItemKind, Mode, Primitive, Radix, StmtKind, TypeKind, UnaryOp};

fn ident(s: &str) -> bool {
    let mut b = s.bytes();
    b.next().is_some_and(|c| c.is_ascii_alphabetic() || c == b'_') && b.all(|c| c.is_ascii_alphanumeric() || c == b'_')
}
fn c_string(s: &str) -> String {
    let mut out = String::from("\"");
    for b in s.bytes() { write!(out, "\\{:03o}", b).unwrap(); }
    out.push('"'); out
}
fn scalar(p: Primitive) -> &'static str {
    match p {
        Primitive::Bool => "bool", Primitive::I8 => "int8_t", Primitive::I16 => "int16_t", Primitive::I32 => "int32_t", Primitive::I64 => "int64_t",
        Primitive::U8 => "uint8_t", Primitive::U16 => "uint16_t", Primitive::U32 => "uint32_t", Primitive::U64 => "uint64_t", Primitive::Usize => "size_t", Primitive::F32 => "float", Primitive::F64 => "double",
    }
}
fn ty(t: &TypeKind) -> Result<String, String> {
    Ok(match t {
        TypeKind::Primitive(p) => scalar(*p).into(),
        TypeKind::Named(n) if n.hash.is_none() && ident(&n.name) => n.name.clone(),
        TypeKind::Handle(t) => match &t.kind {
            TypeKind::Named(n) if n.hash.is_none() && n.name == "CVoid" => "void *".into(),
            TypeKind::Named(n) if n.hash.is_none() && ident(&n.name) => format!("struct {} *", n.name),
            other => format!("{} *", ty(other)?),
        },
        _ => return Err("unsupported native binding type".into()),
    })
}
fn binary(op: BinaryOp) -> &'static str {
    use BinaryOp::*;
    match op { Or=>"||",And=>"&&",Eq=>"==",Ne=>"!=",Lt=>"<",Le=>"<=",Gt=>">",Ge=>">=",BitOr=>"|",BitXor=>"^",BitAnd=>"&",Shl=>"<<",Shr=>">>",Add=>"+",Sub=>"-",Mul=>"*",Div=>"/",Rem=>"%" }
}
fn expr(e: &Expr, inouts: &[String]) -> Result<String, String> {
    Ok(match &e.kind {
        ExprKind::Integer(n) => format!("{}{}", match n.radix { Radix::Binary => "0b", Radix::Decimal => "", Radix::Hex => "0x" }, n.digits),
        ExprKind::Float(n) => n.decimal.clone(), ExprKind::String(s) => c_string(s), ExprKind::Bool(b) => b.to_string(),
        ExprKind::Name(n) if ident(n) => if inouts.contains(n) { format!("(*zn_inout_{n})") } else { n.clone() },
        ExprKind::Field(e, f) if ident(f) => format!("({}).{}", expr(e, inouts)?, f),
        ExprKind::Index(e, i) => format!("({})[{}]", expr(e, inouts)?, expr(i, inouts)?),
        ExprKind::Unary(op, e) => format!("({}{})", match op { UnaryOp::Neg=>"-", UnaryOp::Not=>"!", UnaryOp::BitNot=>"~" }, expr(e, inouts)?),
        ExprKind::Binary(op, a, b) => format!("({} {} {})", expr(a, inouts)?, binary(*op), expr(b, inouts)?),
        ExprKind::Cast { ty: t, value, .. } => format!("(({})({}))", ty(&t.kind)?, expr(value, inouts)?),
        ExprKind::Call(name, args) if name.member.is_none() && ident(&name.name) => {
            if args.iter().any(|a| a.mode != Mode::Value) { return Err("native call arguments must be values".into()); }
            let args = args.iter().map(|a| expr(&a.value, inouts)).collect::<Result<Vec<_>, _>>()?;
            match (name.name.as_str(), args.as_slice()) {
                ("c_addr", [x]) => format!("(&({x}))"), ("c_deref", [x]) => format!("(*({x}))"),
                ("c_null", []) => "NULL".into(), ("c_zero", []) => "{0}".into(),
                ("c_len", [x]) if ident(x) => format!("{x}_len"),
                ("c_cstr", [x]) if ident(x) => format!("zn_cstr_{x}"),
                ("c_addr" | "c_deref" | "c_null" | "c_zero" | "c_len" | "c_cstr", _) => return Err(format!("invalid arguments to binding operation {}", name.name)),
                (n, _) => format!("{n}({})", args.join(", ")),
            }
        }
        _ => return Err("unsupported native binding expression".into()),
    })
}
fn block(b: &Block, out: &mut String, inouts: &[String]) -> Result<(), String> {
    out.push_str("{\n");
    for s in &b.kind { stmt(&s.kind, out, inouts)?; }
    out.push_str("}\n"); Ok(())
}
fn stmt(s: &StmtKind, out: &mut String, inouts: &[String]) -> Result<(), String> {
    match s {
        StmtKind::Let { name, ty: Some(t), value, .. } if ident(name) => writeln!(out, "{} {} = {};", ty(&t.kind)?, name, expr(value, inouts)?).unwrap(),
        StmtKind::Let { name, ty: None, value, .. } if ident(name) => {
            if matches!(&value.kind, ExprKind::Call(n, _) if n.member.is_none() && n.name == "c_zero") {
                return Err("c_zero() needs an explicitly typed local".into());
            }
            writeln!(out, "__auto_type {} = {};", name, expr(value, inouts)?).unwrap();
        }
        StmtKind::Assign { place, op, value } => writeln!(out, "{} {} {};", expr(place, inouts)?, match op { AssignOp::Set => "=".into(), AssignOp::Compound(op) => format!("{}=", binary(*op)) }, expr(value, inouts)?).unwrap(),
        StmtKind::If { cond, then, otherwise } => {
            write!(out, "if ({}) ", expr(cond, inouts)?).unwrap(); block(then, out, inouts)?;
            if let Some(otherwise) = otherwise { out.push_str("else "); match otherwise { Else::Block(b) => block(b, out, inouts)?, Else::If(s) => stmt(&s.kind, out, inouts)? } }
        }
        StmtKind::While { cond, body } => { write!(out, "while ({}) ", expr(cond, inouts)?).unwrap(); block(body, out, inouts)?; }
        StmtKind::For { name, iter: ForIter::Range(lo, hi), body } if ident(name) => { write!(out, "for (int64_t {name} = {}; {name} < {}; ++{name}) ", expr(lo, inouts)?, expr(hi, inouts)?).unwrap(); block(body, out, inouts)?; }
        StmtKind::Return(e) => writeln!(out, "return{};", e.as_ref().map(|e| expr(e, inouts).map(|s| format!(" {s}"))).transpose()?.unwrap_or_default()).unwrap(),
        StmtKind::Break => out.push_str("break;\n"), StmtKind::Continue => out.push_str("continue;\n"),
        StmtKind::Call(e) => writeln!(out, "{};", expr(e, inouts)?).unwrap(),
        _ => return Err("unsupported native binding statement".into()),
    } Ok(())
}
fn params(sig: &zorn_syntax::Signature) -> Result<String, String> {
    let mut result = Vec::new();
    for p in &sig.params {
        if !ident(&p.name) { return Err("invalid native parameter name".into()); }
        match (&p.ty.kind, p.mode) {
            (TypeKind::Str, Mode::In) => { result.push(format!("const char *{}", p.name)); result.push(format!("size_t {}_len", p.name)); }
            (TypeKind::Bytes, mode) => { result.push(format!("{}uint8_t *{}", if mode == Mode::In { "const " } else { "" }, p.name)); result.push(format!("size_t {}_len", p.name)); }
            (t, Mode::Value | Mode::In) => result.push(format!("{} {}", ty(t)?, p.name)),
            (t, Mode::InOut) => result.push(format!("{} *zn_inout_{}", ty(t)?, p.name)),
            _ => return Err("unsupported native parameter mode".into()),
        }
    }
    Ok(if result.is_empty() { "void".into() } else { result.join(", ") })
}
fn string_arg(a: &Arg) -> Result<&str, String> {
    if a.mode == Mode::Value && let ExprKind::String(s) = &a.value.kind { return Ok(s); }
    Err("expected a literal string".into())
}
struct Callback { wrapper: String, target: String, signature: String, params: Vec<&'static str>, ret: &'static str, failure: String }
fn callback(args: &[Arg]) -> Result<Callback, String> {
    if args.len() != 4 { return Err("callback requires wrapper, target, signature and failure value".into()); }
    let wrapper = string_arg(&args[0])?; let target = string_arg(&args[1])?; let signature = string_arg(&args[2])?;
    if !ident(wrapper) || !ident(target) { return Err("callback names must be identifiers".into()); }
    let (a, r) = signature.strip_prefix("fn(").and_then(|s| s.split_once(")->")).ok_or("invalid callback signature")?;
    fn c(s: &str) -> Option<&'static str> { Some(match s { "bool"=>"bool", "i8"=>"int8_t", "i16"=>"int16_t", "i32"=>"int32_t", "i64"=>"int64_t", "u8"=>"uint8_t", "u16"=>"uint16_t", "u32"=>"uint32_t", "u64"=>"uint64_t", "usize"=>"size_t", "f32"=>"float", "f64"=>"double", _=>return None }) }
    let params = if a.is_empty() { vec![] } else { a.split(',').map(|s| c(s).ok_or("unsupported callback parameter")).collect::<Result<Vec<_>, _>>()? };
    let ret = if r == "void" { "void" } else { c(r).ok_or("unsupported callback return")? };
    let failure = if ret == "void" { if string_arg(&args[3])? != "void" { return Err("void callback failure must be \"void\"".into()); } String::new() } else { expr(&args[3].value, &[])? };
    Ok(Callback { wrapper: wrapper.into(), target: target.into(), signature: signature.into(), params, ret, failure })
}
/// Binding modules are parsed as Zorn, not passed through as source text.
pub fn lower(sources: &[(String, Vec<u8>)]) -> Result<String, String> {
    let mut headers = String::new(); let mut declarations = String::new(); let mut bodies = String::new(); let mut callbacks = Vec::new();
    for (path, bytes) in sources {
        let (ast, diagnostics) = zorn_syntax::parse_program(bytes, path);
        let ast = ast.ok_or_else(|| format!("{}: {}", path, diagnostics.first().map_or("invalid binding source", |d| d.message.as_str())))?;
        let FileKind::Program(items) = ast.kind else { return Err(format!("{path}: patches cannot be native bindings")) };
        for item in items {
            match item.kind {
                ItemKind::Main(b) => for s in b.kind {
                    let StmtKind::Call(e) = s.kind else { return Err("only header() and callback() are allowed at binding top level".into()) };
                    let ExprKind::Call(name, args) = e.kind else { return Err("expected binding directive".into()) };
                    if name.member.is_some() { return Err("invalid binding directive".into()); }
                    match name.name.as_str() {
                        "header" if args.len() == 1 => { let h = string_arg(&args[0])?; if h.is_empty() || !h.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_'|b'-'|b'.'|b'/')) || h.starts_with('/') || h.split('/').any(|p| p.is_empty() || p == "." || p == "..") { return Err("invalid header name".into()); } writeln!(headers, "#include <{h}>").unwrap(); }
                        "ctype" if args.len() == 2 => {
                            let alias = string_arg(&args[0])?;
                            let spelling = string_arg(&args[1])?;
                            let words = spelling.replace('*', " * ");
                            let parts = words.split_whitespace().collect::<Vec<_>>();
                            if !ident(alias) || parts.is_empty() || parts.iter().any(|p| *p != "*" && !ident(p)) {
                                return Err("invalid C type alias".into());
                            }
                            writeln!(declarations, "typedef {spelling} {alias};").unwrap();
                        }
                        "callback" => callbacks.push(callback(&args)?),
                        _ => return Err("invalid binding directive".into()),
                    }
                },
                ItemKind::Function(f) => {
                    let sig = &f.signature;
                    if sig.name.member.is_some() || !ident(&sig.name.name) || sig.caps.is_some() { return Err("invalid native binding function signature".into()); }
                    let ret = sig.ret.as_ref().map(|t| ty(&t.kind)).transpose()?.unwrap_or_else(|| "void".into());
                    let signature = format!("{ret} {}({})", sig.name.name, params(sig)?);
                    writeln!(declarations, "{signature};").unwrap();
                    let inouts = sig.params.iter().filter(|p| p.mode == Mode::InOut).map(|p| p.name.clone()).collect::<Vec<_>>();
                    let mut body = String::new(); block(&f.body, &mut body, &inouts)?;
                    writeln!(bodies, "{signature} {{").unwrap();
                    for p in &sig.params {
                        if matches!(p.ty.kind, TypeKind::Str) && p.mode == Mode::In && body.contains(&format!("zn_cstr_{}", p.name)) {
                            writeln!(bodies, "char *zn_cstr_{} __attribute__((cleanup(zn_cstr_free))) = zn_cstr_make({}, {}_len);", p.name, p.name, p.name).unwrap();
                        }
                    }
                    bodies.push_str(&body[2..]);
                }
                _ => return Err("binding modules contain only functions, header() and callback()".into()),
            }
        }
    }
    let mut out = format!("\n{headers}\n");
    if bodies.contains("zn_cstr_make(") {
        out.push_str("#include <stdlib.h>\n#include <string.h>\nstatic void zn_cstr_free(char **p) { free(*p); }\nstatic char *zn_cstr_make(const char *s, size_t n) { if (n == SIZE_MAX || (n && memchr(s, 0, n))) return NULL; char *p = malloc(n + 1); if (p) { if (n) memcpy(p, s, n); p[n] = 0; } return p; }\n");
    }
    if !callbacks.is_empty() {
        out.push_str("#include \"zorn_callback.h\"\n#include <stdatomic.h>\nstatic _Atomic(const zorn_callback_host_t *) zn_callback_host;\nstatic atomic_flag zn_callback_initializing = ATOMIC_FLAG_INIT;\n");
        for (i, cb) in callbacks.iter().enumerate() {
            writeln!(out, "static void *zn_callback_token_{i};").unwrap();
            let args = cb.params.iter().enumerate().map(|(i,t)| format!("{t} a{i}")).collect::<Vec<_>>();
            writeln!(out, "static {} {}({}) {{", cb.ret, cb.wrapper, if args.is_empty() { "void".into() } else { args.join(", ") }).unwrap();
            if !args.is_empty() { writeln!(out, "const void *args[] = {{{}}};", (0..args.len()).map(|i| format!("&a{i}")).collect::<Vec<_>>().join(", ")).unwrap(); }
            if cb.ret != "void" { writeln!(out, "{} result;", cb.ret).unwrap(); }
            out.push_str("const zorn_callback_host_t *host = atomic_load_explicit(&zn_callback_host, memory_order_acquire);\n");
            writeln!(out, "if (!host || host->call(zn_callback_token_{i}, {}, {})) {{ {} }}", if args.is_empty() { "NULL" } else { "args" }, if cb.ret == "void" { "NULL" } else { "&result" }, if cb.ret == "void" { "return;".into() } else { format!("return {};", cb.failure) }).unwrap();
            if cb.ret != "void" { out.push_str("return result;\n"); } out.push_str("}\n");
        }
        out.push_str("int zorn_native_callbacks_init(const zorn_callback_host_t *host) {\nif (!host || host->abi_version != 1 || host->size < sizeof(*host) || !host->bind || !host->call) return -1;\nif (atomic_flag_test_and_set_explicit(&zn_callback_initializing, memory_order_acq_rel)) return -1;\n");
        for (i, cb) in callbacks.iter().enumerate() { writeln!(out, "if (host->bind(host->user, {}, {}, &zn_callback_token_{i})) return -1;", c_string(&cb.target), c_string(&cb.signature)).unwrap(); }
        out.push_str("atomic_store_explicit(&zn_callback_host, host, memory_order_release); return 0;\n}\n");
    }
    out.push_str(&declarations); out.push_str(&bodies); Ok(out)
}

/// Re-declare the verified import ABI by its real symbol so C checks each binding definition.
pub fn import_prototypes(ast: &zorn_syntax::Program) -> Result<String, String> {
    let FileKind::Program(items) = &ast.kind else { return Err("expected a program".into()) };
    let mut out = String::new();
    for item in items {
        if let ItemKind::Extern(e) = &item.kind
            && matches!(e.signature.caps.as_deref(), Some([cap]) if cap == "native")
        {
            let sig = &e.signature;
            if sig.name.member.is_some() || !ident(&sig.name.name) { return Err("invalid native import name".into()); }
            let ret = sig.ret.as_ref().map(|t| ty(&t.kind)).transpose()?.unwrap_or_else(|| "void".into());
            writeln!(out, "extern {ret} {}({});", sig.name.name, params(sig)?).unwrap();
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{native_project::{build_adapter, NativeProject}, pipeline::Scratch};

    fn binding(text: &str) -> String {
        lower(&[("binding.zorn".into(), text.as_bytes().to_vec())]).unwrap()
    }

    #[test]
    fn unrelated_system_header_checks_records_and_calls() {
        let c = binding(r#"
            header("time.h");
            ctype("Timespec", "struct timespec");
            fn clock_seconds() -> i64 {
                let mut ts: Timespec = c_zero();
                if timespec_get(c_addr(ts), TIME_UTC) == 0 { return -1; }
                let seconds = ts.tv_sec;
                return cast<i64>(seconds) + c_test_value();
            }
        "#);
        let tmp = Scratch::new("binding-test").unwrap();
        let native = NativeProject { sources: vec![], libraries: vec![], bindings: vec![] };
        build_adapter(&format!("#include \"zorn_platform.h\"\nstatic int c_test_value(void) {{ return 0; }}\n{c}"), &native, &tmp.0).unwrap();
        let bad = binding("header(\"time.h\"); fn bad() -> i32 { return timespec_get(1, TIME_UTC); }");
        assert!(build_adapter(&format!("#include \"zorn_platform.h\"\n{bad}"), &native, &tmp.0).is_err());
    }

    #[test]
    fn binding_definition_must_match_verified_import() {
        let c = binding("fn value(x: i64) -> i32 { return 0; }");
        let (ast, _) = zorn_syntax::parse_program("extern \"C\" fn value(x: i32) caps [native] -> i32;", "app.zorn");
        let prototypes = import_prototypes(&ast.unwrap()).unwrap();
        let tmp = Scratch::new("binding-signature").unwrap();
        let native = NativeProject { sources: vec![], libraries: vec![], bindings: vec![] };
        assert!(build_adapter(&format!("#include \"zorn_platform.h\"\n{c}{prototypes}"), &native, &tmp.0).is_err());
    }

    #[test]
    fn callback_adapter_accepts_header_checked_c_signature() {
        let c = binding(r#"
            header("stdlib.h");
            ctype("ConstPtr", "const void *");
            callback("dispatch_compare", "compare", "fn()->i32", 1);
            fn compare_c(a: ConstPtr, b: ConstPtr) -> i32 {
                return dispatch_compare();
            }
            fn use_compare() -> void {
                qsort(c_null(), 0, 0, compare_c);
            }
        "#);
        let tmp = Scratch::new("binding-callback").unwrap();
        let native = NativeProject { sources: vec![], libraries: vec![], bindings: vec![] };
        build_adapter(&format!("#include \"zorn_platform.h\"\n{c}"), &native, &tmp.0).unwrap();
    }

    #[test]
    fn callbacks_publish_only_after_all_binds_and_refuse_rebinding() {
        let binding = binding(r#"
            callback("cb_one", "one", "fn()->i32", 11);
            callback("cb_two", "two", "fn()->i32", 22);
        "#);
        let harness = r#"
            #include <string.h>
            static int fail_second, token_one, token_two;
            static int bind_callback(void *user, const char *name, const char *sig, void **token) {
                (void)user; (void)sig;
                if (cb_one() != 11 || cb_two() != 22) return -1;
                if (!strcmp(name, "one")) { *token = &token_one; return 0; }
                if (fail_second) return -1;
                *token = &token_two; return 0;
            }
            static int call_callback(void *token, const void *const *args, void *result) {
                (void)args;
                *(int32_t *)result = token == &token_one ? 101 : 102;
                return 0;
            }
            static const zorn_callback_host_t host = {1, sizeof(host), NULL, bind_callback, call_callback};
            int test_init(int fail) { fail_second = fail; return zorn_native_callbacks_init(&host); }
            int test_one(void) { return cb_one(); }
            int test_two(void) { return cb_two(); }
        "#;
        for fail in [false, true] {
            let tmp = Scratch::new("binding-publish").unwrap();
            let native = NativeProject { sources: vec![], libraries: vec![], bindings: vec![] };
            let library = build_adapter(&format!("#include \"zorn_platform.h\"\n{binding}{harness}"), &native, &tmp.0).unwrap();
            unsafe {
                use std::{ffi::CString, os::unix::ffi::OsStrExt};
                let path = CString::new(library.as_os_str().as_bytes()).unwrap();
                let handle = libc::dlopen(path.as_ptr(), libc::RTLD_NOW);
                assert!(!handle.is_null());
                let symbols = [c"test_init", c"test_one", c"test_two"].map(|name| libc::dlsym(handle, name.as_ptr()));
                assert!(symbols.iter().all(|symbol| !symbol.is_null()));
                let init: unsafe extern "C" fn(i32) -> i32 = std::mem::transmute(symbols[0]);
                let one: unsafe extern "C" fn() -> i32 = std::mem::transmute(symbols[1]);
                let two: unsafe extern "C" fn() -> i32 = std::mem::transmute(symbols[2]);
                assert_eq!((one(), two()), (11, 22));
                assert_eq!(init(i32::from(fail)), if fail { -1 } else { 0 });
                assert_eq!((one(), two()), if fail { (11, 22) } else { (101, 102) });
                assert_eq!(init(0), -1);
                assert_eq!((one(), two()), if fail { (11, 22) } else { (101, 102) });
                libc::dlclose(handle);
            }
        }
    }

    #[test]
    fn strings_are_terminated_and_embedded_nuls_rejected() {
        let c = binding(r#"
            header("string.h");
            fn native_length(in text: str) -> i32 {
                if c_cstr(text) == c_null() { return -1; }
                return cast<i32>(strlen(c_cstr(text)));
            }
        "#);
        let tmp = Scratch::new("binding-string").unwrap();
        let native = NativeProject { sources: vec![], libraries: vec![], bindings: vec![] };
        let library = build_adapter(&format!("#include \"zorn_platform.h\"\n{c}"), &native, &tmp.0).unwrap();
        unsafe {
            use std::{ffi::CString, os::unix::ffi::OsStrExt};
            let path = CString::new(library.as_os_str().as_bytes()).unwrap();
            let handle = libc::dlopen(path.as_ptr(), libc::RTLD_NOW);
            assert!(!handle.is_null());
            let symbol = libc::dlsym(handle, c"native_length".as_ptr());
            assert!(!symbol.is_null());
            let length: unsafe extern "C" fn(*const u8, usize) -> i32 = std::mem::transmute(symbol);
            assert_eq!(length(b"hello".as_ptr(), 5), 5);
            assert_eq!(length(b"a\0b".as_ptr(), 3), -1);
            libc::dlclose(handle);
        }
    }

    #[test]
    fn binding_rejects_bad_directives_and_callback_signatures() {
        for text in [
            "header(\"../evil.h\");",
            "ctype(\"X\", \"int; injected\");",
            "callback(\"cb\", \"f\", \"fn(i32)->Handle<X>\", 0);",
            "fn f() -> i32 { let x = c_zero(); return x; }",
            "fn f() -> i32 { return c_addr(); }",
        ] {
            assert!(lower(&[("bad.zorn".into(), text.as_bytes().to_vec())]).is_err(), "{text}");
        }
    }
}
