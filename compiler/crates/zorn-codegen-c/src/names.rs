//! Injective name mangling, C spellings of types and constants, and C string literals
//! (DESIGN.md §6 "Names").
//!
//! User identifiers only ever appear behind one of the prefixes below, so they cannot collide with
//! a C keyword, a libc name, a header identifier (`zorn_*` without these prefixes), or each other:
//!
//! | Kind | Spelling |
//! |---|---|
//! | struct / enum type | `zorn_t_<Name>` |
//! | struct / enum type `m::Name` of a module (§10.6.6) | `zorn_tm_<len(m)>_<m>_<Name>` |
//! | free function | `zorn_fn_<name>` |
//! | free function `m::f` of a module | `zorn_fm_<len(m)>_<m>_<f>` |
//! | cell function `c.f` | `zorn_ce_<len(c)>_<c>_<f>` |
//! | field | `f_<name>` |
//! | local or parameter | `v_<name>` |
//! | compiler temporary | `t<N>_` (no user name is mangled to this shape) |
//! | struct / enum of the base program in a migration | `zorn_o_<Name>_<hash8>`, `zorn_om_<len(m)>_<m>_<Name>_<hash8>` |
//! | conversion of migration plan entry `n` | `zorn_m_<n>` |
//! | everything else the generator invents | `zorn_g_…` |

use std::fmt::Write;

pub fn type_name(name: &str) -> String {
    match name.split_once("::") {
        Some((module, item)) => format!("zorn_tm_{}_{module}_{item}", module.len()),
        None => format!("zorn_t_{name}"),
    }
}

/// A struct or enum of the base program read by a migration: `zorn_o_<Name>_<hash8>`. Names are
/// unique within one program, so the prefix only serves the reader; `zorn_o_` cannot meet `zorn_t_`.
pub fn old_type_name(name: &str, hash: &str) -> String {
    let hash = &hash[..hash.len().min(8)];
    match name.split_once("::") {
        Some((module, item)) => format!("zorn_om_{}_{module}_{item}_{hash}", module.len()),
        None => format!("zorn_o_{name}_{hash}"),
    }
}

/// The conversion of migration plan entry `n` (ticket tk-c935fa).
pub fn migration(n: usize) -> String { format!("zorn_m_{n}") }

pub fn fn_name(qualified: &str) -> String {
    match qualified.split_once('.') {
        Some((cell, member)) => format!("zorn_ce_{}_{cell}_{member}", cell.len()),
        None => match qualified.split_once("::") {
            Some((module, item)) => format!("zorn_fm_{}_{module}_{item}", module.len()),
            None => format!("zorn_fn_{qualified}"),
        },
    }
}

pub fn field(name: &str) -> String { format!("f_{name}") }

pub fn local(name: &str) -> String { format!("v_{name}") }

pub fn temp(n: usize) -> String { format!("t{n}_") }

/// The helper suffix of an integer type (`zorn_add_<tag>`), or `None` for any other type.
pub fn int_tag(ty: &str) -> Option<&'static str> {
    Some(match ty {
        "i8" => "i8", "i16" => "i16", "i32" => "i32", "i64" => "i64",
        "u8" => "u8", "u16" => "u16", "u32" => "u32", "u64" => "u64", "usize" => "usize",
        _ => return None,
    })
}

pub fn is_signed(ty: &str) -> bool { matches!(ty, "i8" | "i16" | "i32" | "i64") }

pub fn is_float(ty: &str) -> bool { matches!(ty, "f32" | "f64") }

pub fn primitive_c(ty: &str) -> Option<&'static str> {
    Some(match ty {
        "bool" => "bool",
        "i8" => "int8_t", "i16" => "int16_t", "i32" => "int32_t", "i64" => "int64_t",
        "u8" => "uint8_t", "u16" => "uint16_t", "u32" => "uint32_t", "u64" => "uint64_t",
        "usize" => "size_t", "f32" => "float", "f64" => "double",
        _ => return None,
    })
}

/// `(min, max)` of an integer type.
pub fn int_range(ty: &str) -> Option<(i128, i128)> {
    Some(match ty {
        "i8" => (i8::MIN.into(), i8::MAX.into()), "i16" => (i16::MIN.into(), i16::MAX.into()),
        "i32" => (i32::MIN.into(), i32::MAX.into()), "i64" => (i64::MIN.into(), i64::MAX.into()),
        "u8" => (0, u8::MAX.into()), "u16" => (0, u16::MAX.into()), "u32" => (0, u32::MAX.into()),
        "u64" | "usize" => (0, u64::MAX.into()),
        _ => return None,
    })
}

/// A C constant expression of exactly `value`, of a type that converts to `ty` without change.
/// The checker has proved that the value fits (`E_LITERAL_RANGE`); a value that does not fit is a
/// compiler bug and is reported by the caller. Negative constants are formed at translation time
/// from a representable magnitude, so no evaluation of generated code applies an operator.
pub fn int_const(ty: &str, value: i128) -> Option<String> {
    let (min, max) = int_range(ty)?;
    if value < min || value > max { return None; }
    Some(match ty {
        "i64" if value == min => "INT64_MIN".into(),
        "i64" if value < 0 => format!("(-INT64_C({}))", -value),
        "i64" => format!("INT64_C({value})"),
        "i32" if value == min => "INT32_MIN".into(),
        "u32" => format!("UINT32_C({value})"),
        "u64" | "usize" => format!("UINT64_C({value})"),
        _ if value < 0 => format!("({value})"),
        _ => format!("{value}"),
    })
}

/// A C literal of exactly the binary64 value `v` (hexadecimal, so no decimal rounding happens in the
/// C compiler). `single` appends the `f` suffix; the caller guarantees `v` is a binary32 value.
pub fn float_const(v: f64, single: bool) -> String {
    let suffix = if single { "f" } else { "" };
    if v == 0.0 {
        return if v.is_sign_negative() { format!("(-0.0{suffix})") } else { format!("0.0{suffix}") };
    }
    let bits = v.to_bits();
    let exp = ((bits >> 52) & 0x7ff) as i64;
    let mantissa = bits & ((1u64 << 52) - 1);
    let (lead, e) = if exp == 0 { (0, -1022) } else { (1, exp - 1023) };
    let magnitude = format!("0x{lead}.{mantissa:013x}p{e:+}{suffix}");
    // Parenthesized, so a negation in front can never form `--`.
    if bits >> 63 != 0 { format!("(-{magnitude})") } else { magnitude }
}

/// A C string literal with the exact bytes of `text`. Every byte outside printable ASCII, and every
/// `?` (trigraphs exist under `-std=c17`), is an octal escape, so the next character can never extend
/// an escape. Long texts are split into adjacent literals at line breaks; adjacent literals
/// concatenate into one string.
pub fn c_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    let mut line = 0usize;
    for &b in text.as_bytes() {
        match b {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'?' => out.push_str("\\077"),
            0x20..=0x7e => out.push(b as char),
            _ => { write!(out, "\\{b:03o}").unwrap(); }
        }
        line += 1;
        if b == b'\n' || line >= 200 {
            out.push_str("\"\n    \"");
            line = 0;
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cell_and_free_functions_cannot_collide() {
        assert_eq!(fn_name("counter.step"), "zorn_ce_7_counter_step");
        assert_eq!(fn_name("counter_step"), "zorn_fn_counter_step");
        assert_ne!(fn_name("a.b_c"), fn_name("a_b.c"));
    }

    #[test]
    fn integer_constants_are_exact() {
        assert_eq!(int_const("i64", i64::MIN.into()).unwrap(), "INT64_MIN");
        assert_eq!(int_const("i64", -5).unwrap(), "(-INT64_C(5))");
        assert_eq!(int_const("u64", u64::MAX.into()).unwrap(), "UINT64_C(18446744073709551615)");
        assert_eq!(int_const("i8", -128).unwrap(), "(-128)");
        assert!(int_const("u8", 256).is_none());
    }

    #[test]
    fn float_constants_are_hexadecimal() {
        assert_eq!(float_const(1.0, false), "0x1.0000000000000p+0");
        assert_eq!(float_const(-0.0, false), "(-0.0)");
        assert_eq!(float_const(-1.5, false), "(-0x1.8000000000000p+0)");
        assert_eq!(float_const(0.125, true), "0x1.0000000000000p-3f");
        assert_eq!(float_const(f64::from_bits(1), false), "0x0.0000000000001p-1022");
    }

    #[test]
    fn strings_escape_trigraphs_and_bytes() {
        assert_eq!(c_string("a??=\"\\é"), "\"a\\077\\077=\\\"\\\\\\303\\251\"");
    }
}
