use std::{fs, path::PathBuf, time::{SystemTime, UNIX_EPOCH}};

use zorn_check::{Platform, check_capabilities};
use zorn_syntax::{Diagnostic, diag::Severity, parse_program};
use serde_json::{Value, json};

fn errors(source: &str, platform: &Platform) -> Vec<Diagnostic> {
    let (ast, diagnostics) = parse_program(source, "platform.zorn");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let (ir, diagnostics) = zorn_ir::lower(ast.unwrap());
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    check_capabilities(&ir, platform).into_iter().filter(|d| d.severity == Severity::Error).collect()
}

#[test]
fn native_platform_requires_explicit_safe_imports() {
    let source = r#"extern "C" fn native_add(x: i32, inout y: i32) caps [native] -> i32;"#;
    let (ast, diagnostics) = parse_program(source, "native.zorn");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let platform = Platform::with_native(&ast.unwrap()).unwrap();
    assert!(errors(source, &platform).is_empty());
    assert!(errors(source, Platform::base()).iter().any(|d| d.code == "E_EXTERN_UNKNOWN"));

    for source in [
        r#"extern "C" fn zorn_clock_now_ns() caps [native] -> u64;"#,
        r#"extern "C" fn bad(in x: i32) caps [native] -> i32;"#,
        r#"extern "C" fn bad(x: Bytes) caps [native] -> i32;"#,
        r#"extern "C" fn bad() caps [native, log] -> i32;"#,
        r#"extern "C" fn bad() caps [native] -> i32; extern "C" fn bad() caps [native] -> i32;"#,
    ] {
        let (ast, diagnostics) = parse_program(source, "native.zorn");
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        assert!(Platform::with_native(&ast.unwrap()).is_err(), "{source}");
    }
}

#[test]
fn embedded_platform_accepts_all_base_imports() {
    let source = r#"
extern "C" fn zorn_clock_now_ns() caps [clock] -> u64;
extern "C" fn zorn_log_str(in text: str) caps [log] -> void;
extern "C" fn zorn_log_i64(record: i64) caps [log] -> void;
extern "C" fn zorn_log_f64(record: f64) caps [log] -> void;
struct EventCounter { unused: u8 }
extern "C" fn zorn_event_open() caps [event] -> Handle<EventCounter>;
extern "C" fn zorn_event_add(h: Handle<EventCounter>, value: u64) caps [event] -> i64;
extern "C" fn zorn_event_take(h: Handle<EventCounter>) caps [event] -> i64;
extern "C" fn zorn_event_close(h: Handle<EventCounter>) caps [event] -> bool;
extern "C" fn zorn_sqrt_f32(x: f32) -> f32;
extern "C" fn zorn_floor_f32(x: f32) -> f32;
extern "C" fn zorn_ceil_f32(x: f32) -> f32;
extern "C" fn zorn_sqrt_f64(y: f64) -> f64;
extern "C" fn zorn_floor_f64(y: f64) -> f64;
extern "C" fn zorn_ceil_f64(y: f64) caps [] -> f64;
"#;
    assert_eq!(errors(source, Platform::base()), []);
}

#[test]
fn extern_conformance_diagnostics_point_at_the_declaration_name() {
    for (source, name) in [
        (include_str!("../../../../tests/conformance/check/fail/unknown-extern.zorn"), "zorn_missing"),
        (include_str!("../../../../tests/conformance/check/fail/extern-wrong-signature.zorn"), "zorn_log_i64"),
        (include_str!("../../../../tests/conformance/check/fail/extern-wrong-capability.zorn"), "zorn_log_i64"),
        (include_str!("../../../../tests/conformance/check/fail/extern-non-c-abi.zorn"), "zorn_clock_now_ns"),
    ] {
        let diagnostics = errors(source, Platform::base());
        let [d] = diagnostics.as_slice() else { panic!("expected one diagnostic, got {diagnostics:?}"); };
        let expected = source.lines().next().unwrap().strip_prefix("//! expect: ").unwrap();
        assert_eq!(format!("{} @ {}:{}", d.code, d.span.line, d.span.col), expected);
        assert_eq!(&source[d.span.start..d.span.end], name);
        match d.code {
            "E_EXTERN_SIG_MISMATCH" if name == "zorn_clock_now_ns" => {
                assert_eq!(d.details["expected_abi"], "C");
                assert_eq!(d.details["found_abi"], "Rust");
                assert_eq!(d.details["expected"], d.details["found"]);
            }
            "E_EXTERN_SIG_MISMATCH" => {
                assert_eq!(d.details["expected"], "fn zorn_log_i64(i64) caps [log] -> void");
                assert_eq!(d.details["found"], "fn zorn_log_i64(u64) caps [log] -> void");
            }
            "E_EXTERN_CAP_MISMATCH" => {
                assert_eq!(d.details["expected"], json!(["log"]));
                assert_eq!(d.details["found"], json!(["clock"]));
            }
            _ => {}
        }
    }
    for source in [
        include_str!("../../../../tests/conformance/check/pass/pure-extern-in-invariant.zorn"),
        include_str!("../../../../tests/conformance/check/pass/logging-capability-chain.zorn"),
    ] {
        assert_eq!(errors(source, Platform::base()), []);
    }
}

#[test]
fn unknown_extern_suggests_nearest_names() {
    let diagnostics = errors(r#"extern "C" fn zorn_sqrt_f65() -> void;"#, Platform::base());
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].code, "E_EXTERN_UNKNOWN");
    assert_eq!(diagnostics[0].details["suggestions"][0], "zorn_sqrt_f64");
}

#[test]
fn calling_signature_is_checked_independently_of_capabilities() {
    for (params, caps, ret, expected_count) in [
        ("in x: i64", "log", "void", 1),
        ("x: i64", "log", "i64", 1),
        ("", "log", "void", 1),
        ("in x: i64", "clock", "void", 2),
    ] {
        let source = format!("extern \"C\" fn\n    zorn_log_i64({params}) caps [{caps}] -> {ret};");
        let diagnostics = errors(&source, Platform::base());
        assert_eq!(diagnostics.len(), expected_count, "{diagnostics:?}");
        let sig = diagnostics.iter().find(|d| d.code == "E_EXTERN_SIG_MISMATCH").unwrap();
        assert_eq!((sig.span.line, sig.span.col), (2, 5));
        assert_eq!(sig.details["expected"], "fn zorn_log_i64(i64) caps [log] -> void");
        assert_ne!(sig.details["expected"], sig.details["found"]);
        if expected_count == 2 {
            assert!(diagnostics.iter().any(|d| d.code == "E_EXTERN_CAP_MISMATCH"));
        }
    }
}

#[test]
fn event_imports_require_c_and_exact_by_value_handle_signatures() {
    let types = "struct EventCounter { unused: u8 } struct Other { unused: u8 }";
    for (decl, code, expected) in [
        (r#"extern "Rust" fn zorn_event_open() caps [event] -> Handle<EventCounter>;"#,
            "E_EXTERN_SIG_MISMATCH", json!("fn zorn_event_open() caps [event] -> Handle<EventCounter>")),
        (r#"extern "C" fn zorn_event_open() caps [event] -> Handle<Other>;"#,
            "E_EXTERN_SIG_MISMATCH", json!("fn zorn_event_open() caps [event] -> Handle<EventCounter>")),
        (r#"extern "C" fn zorn_event_close(in h: Handle<EventCounter>) caps [event] -> bool;"#,
            "E_EXTERN_SIG_MISMATCH", json!("fn zorn_event_close(Handle<EventCounter>) caps [event] -> bool")),
        ("extern \"C\" fn zorn_event_close(h: Handle< // marker\nEventCounter>) caps [clock] -> bool;",
            "E_EXTERN_CAP_MISMATCH", json!(["event"])),
    ] {
        let diagnostics = errors(&format!("{types}\n{decl}"), Platform::base());
        let [diagnostic] = diagnostics.as_slice() else { panic!("expected one diagnostic, got {diagnostics:?}"); };
        assert_eq!(diagnostic.code, code);
        assert_eq!(diagnostic.details["expected"], expected);
    }
}

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn override_platform_replaces_the_base_and_rejects_inconsistent_catalogs() {
    let dir = std::env::temp_dir().join(format!("zorn-check-platform-{}-{}", std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir(&dir).unwrap();
    let scratch = Scratch(dir);
    let path = scratch.0.join("custom.zornplatform.json");
    assert!(Platform::load(&path).unwrap_err().contains("custom.zornplatform.json"));
    let mut catalog = json!({
        "platform": "custom", "abi_version": 1,
        "caps": [{"name": "inspect", "doc": "Inspect host data."}],
        "imports": [{"name": "zorn_probe", "sig": "fn zorn_probe(in str, usize) caps [inspect] -> bool",
            "cap": "inspect", "params": [{"mode": "in", "type": "str"}, {"mode": "value", "type": "usize"}],
            "ret": "bool", "doc": "Read a host probe."}],
    });
    let write = |v: &Value| fs::write(&path, v.to_string()).unwrap();
    write(&catalog);
    let platform = Platform::load(&path).unwrap();
    let custom = r#"extern "C" fn zorn_probe(in label: str, offset: usize) caps [inspect] -> bool;"#;
    let base = r#"extern "C" fn zorn_clock_now_ns() caps [clock] -> u64;"#;
    assert_eq!(errors(custom, &platform), []);
    assert!(errors(custom, Platform::base()).iter().any(|d| d.code == "E_EXTERN_UNKNOWN"));
    let diagnostics = errors(base, &platform);
    assert!(diagnostics.iter().any(|d| d.code == "E_EXTERN_UNKNOWN"));
    assert!(diagnostics.iter().any(|d| d.code == "E_CAP_UNKNOWN"));

    let duplicate_caps = json!([catalog["caps"][0], catalog["caps"][0]]);
    let duplicate_imports = json!([catalog["imports"][0], catalog["imports"][0]]);
    for (field, invalid, expected) in [
        ("/abi_version", json!(2), "ABI version"),
        ("/caps", duplicate_caps, "duplicate capability"),
        ("/imports", duplicate_imports, "duplicate import"),
        ("/imports/0/cap", json!("missing"), "undeclared capability"),
        ("/imports/0/cap", Value::Null, "invalid signature"),
        ("/imports/0/sig", json!("fn zorn_probe(in str, usize) caps [inspect] -> i64"), "invalid signature"),
        ("/imports/0/params/0/mode", json!("value"), "invalid parameter"),
        ("/imports/0/params/0/mode", json!("inout"), "invalid parameter"),
        ("/imports/0/params/1", json!({"mode": "in", "type": "Handle<Node>"}), "invalid parameter"),
        ("/imports/0/params/1/type", json!("Handle<u64>"), "invalid parameter"),
        ("/imports/0/ret", json!("Handle<Option<Node>>"), "invalid return type"),
        ("/imports/0/ret", json!("str"), "invalid return type"),
    ] {
        let original = std::mem::replace(catalog.pointer_mut(field).unwrap(), invalid);
        write(&catalog);
        let error = Platform::load(&path).unwrap_err();
        assert!(error.contains(expected), "{field}: {error}");
        *catalog.pointer_mut(field).unwrap() = original;
    }
    fs::write(&path, "{").unwrap();
    assert!(Platform::load(&path).unwrap_err().contains("custom.zornplatform.json"));
}
