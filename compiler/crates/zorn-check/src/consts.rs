//! Literal ranges and the constant folding needed for compile-time traps (§4.7, §4.8).
use zorn_syntax::{BinaryOp, Expr, ExprKind, IntegerLiteral, Primitive, Radix, UnaryOp};

use crate::types::is_signed;

pub(crate) fn int_value(lit: &IntegerLiteral) -> Option<u64> {
    let radix = match lit.radix { Radix::Binary => 2, Radix::Decimal => 10, Radix::Hex => 16 };
    u64::from_str_radix(&lit.digits, radix).ok()
}

pub(crate) fn int_range(p: Primitive) -> (i128, i128) {
    use Primitive::*;
    let bits = match p { I8 | U8 => 8, I16 | U16 => 16, I32 | U32 => 32, _ => 64 };
    if is_signed(p) { (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1) } else { (0, (1i128 << bits) - 1) }
}

/// Whether a literal, negated or not, has a value of its integer type.
pub(crate) fn int_fits(lit: &IntegerLiteral, p: Primitive, negated: bool) -> bool {
    let Some(value) = int_value(lit) else { return false };
    let (min, max) = int_range(p);
    let value = i128::from(value);
    if negated { -value >= min } else { value <= max }
}

/// Mirrors the IR encoder: a finite, nonzero-unless-written-as-zero binary value of the type.
pub(crate) fn float_fits(decimal: &str, p: Primitive) -> bool {
    let nonzero = decimal.split('e').next().unwrap_or_default().bytes().any(|b| matches!(b, b'1'..=b'9'));
    let (finite, zero) = match p {
        Primitive::F32 => match decimal.parse::<f32>() { Ok(v) => (v.is_finite(), v == 0.0), Err(_) => return false },
        _ => match decimal.parse::<f64>() { Ok(v) => (v.is_finite(), v == 0.0), Err(_) => return false },
    };
    finite && (!zero || !nonzero)
}

fn float_literal(e: &Expr) -> Option<f64> {
    match &e.kind {
        ExprKind::Float(lit) if lit.suffix == Some(Primitive::F32) => lit.decimal.parse::<f32>().ok().map(f64::from),
        ExprKind::Float(lit) => lit.decimal.parse().ok(),
        ExprKind::Unary(UnaryOp::Neg, inner) => Some(-float_literal(inner)?),
        _ => None,
    }
}

/// The value of an integer expression made of literals and operations that cannot trap.
pub(crate) fn const_int(e: &Expr, ty: Primitive, int_type: &impl Fn(&Expr) -> Option<Primitive>) -> Option<i128> {
    let (min, max) = int_range(ty);
    let checked = |v: i128| (min..=max).contains(&v).then_some(v);
    let wrap = |v: i128| {
        let modulus = max - min + 1;
        let low = v.rem_euclid(modulus);
        if low > max { low - modulus } else { low }
    };
    match &e.kind {
        ExprKind::Integer(lit) => checked(i128::from(int_value(lit)?)),
        ExprKind::Cast { truncate, value, .. } => {
            if !truncate {
                if let ExprKind::Bool(b) = value.kind { return Some(i128::from(b)); }
                if let Some(f) = float_literal(value) {
                    return if f.is_finite() { checked(f.trunc() as i128) } else { None };
                }
            }
            let v = const_int(value, int_type(value)?, int_type)?;
            if *truncate { Some(wrap(v)) } else { checked(v) }
        }
        ExprKind::Call(q, args) if q.member.is_none() && args.len() == 2 && q.name.starts_with("wrapping_") => {
            let a = const_int(&args[0].value, ty, int_type)?;
            let b = const_int(&args[1].value, ty, int_type)?;
            Some(wrap(match q.name.as_str() {
                "wrapping_add" => a + b, "wrapping_sub" => a - b, "wrapping_mul" => a.wrapping_mul(b),
                _ => return None,
            }))
        }
        ExprKind::Unary(UnaryOp::Neg, inner) => match &inner.kind {
            ExprKind::Integer(lit) => checked(-i128::from(int_value(lit)?)),
            _ => checked(-const_int(inner, ty, int_type)?),
        },
        ExprKind::Unary(UnaryOp::BitNot, inner) => {
            let v = const_int(inner, ty, int_type)?;
            checked(if is_signed(ty) { !v } else { max - v })
        }
        ExprKind::Binary(op, l, r) => {
            use BinaryOp::*;
            let a = const_int(l, ty, int_type)?;
            if matches!(op, Shl | Shr) {
                let bits = (max - min).count_ones();
                let n = const_int(r, Primitive::U32, int_type)?;
                if n >= i128::from(bits) { return None; }
                return match op {
                    Shl => {
                        let mask = (1i128 << bits) - 1;
                        let v = (a << n) & mask;
                        checked(if is_signed(ty) && v > max { v - (1i128 << bits) } else { v })
                    }
                    _ => checked(a >> n),
                };
            }
            let b = const_int(r, ty, int_type)?;
            checked(match op {
                Add => a + b,
                Sub => a - b,
                Mul => a.checked_mul(b)?,
                Div if b != 0 => a / b,
                Rem if b != 0 => a % b,
                BitAnd => a & b,
                BitOr => a | b,
                BitXor => a ^ b,
                _ => return None,
            })
        }
        _ => None,
    }
}
