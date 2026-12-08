use super::*;
use zorn_ir::ProgramIr;

fn checked_program() -> ProgramIr {
    let (program, diagnostics) = zorn_syntax::parse_program(include_str!("../fixtures/unit_counter.zorn"), "unit_counter.zorn");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    crate::pipeline::check(&mut Ctx::new(false, None), program.unwrap()).unwrap()
}

#[test]
fn entry_lookup_excludes_lifecycle_and_helpers() {
    let ir = checked_program();
    for (name, qualified, mode) in [("read", "unitcounter.read", Mode::In), ("add", "unitcounter.add", Mode::InOut)] {
        let short = entry(&ir, name).unwrap();
        assert_eq!(qname(&short.name), qualified);
        assert_eq!(short.params[0].mode, mode);
        assert!(std::ptr::eq(short, entry(&ir, qualified).unwrap()));
    }
    for name in ["unitcounter.init", "step", "unitcounter.destroy", "helper", "checked_count", "other.read"] {
        assert!(entry(&ir, name).is_none(), "{name} is not a callable entry");
    }
}

#[test]
fn integer_lowering_uses_exact_signed_and_unsigned_bounds() {
    let ir = checked_program();
    for (ty, token, accepted) in [
        ("i64", "-9223372036854775808", true),
        ("i64", "-9223372036854775809", false),
        ("i64", "9223372036854775807", true),
        ("i64", "9223372036854775808", false),
        ("u64", "0", true),
        ("u64", "-1", false),
        ("u64", "9007199254740993", true),
        ("u64", "18446744073709551615", true),
        ("u64", "18446744073709551616", false),
        ("u64", "5.0", false),
    ] {
        let mut out = String::new();
        let value = serde_json::from_str(token).unwrap();
        assert_eq!(literal(&ir.types, ty, value, &mut out).is_some(), accepted, "{token} as {ty}");
        if accepted {
            assert_eq!(out, format!("{token}{ty}"));
        }
    }
}

#[test]
fn handle_detection_follows_nested_parameter_types() {
    let ir = checked_program();
    let handle = entry(&ir, "handle").unwrap();
    assert!(contains_handles(&ir.types, &type_name(&handle.params[1].ty)));
    let add = entry(&ir, "add").unwrap();
    assert!(!contains_handles(&ir.types, &type_name(&add.params[0].ty)));
}
