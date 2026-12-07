use std::collections::BTreeMap;

use al_syntax::{ExprKind, NamedType, Program, QName, TokenKind, Type, TypeKind};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{ProgramIr, TypeTable, hash, layout::scalar_hash, qname, type_name, walk::expressions};

const DOMAIN: &str = "ir/v1";

fn tagged(domain: &str, key: &str, value: Value) -> Value {
    Value::Object(Map::from_iter([("agentlang".into(), domain.into()), (key.into(), value)]))
}

pub(crate) fn slots(ast: &Program) -> Vec<Option<String>> {
    let mut slots = Vec::new();
    expressions(ast, |_| slots.push(None));
    slots
}

pub(crate) fn encode(ir: &ProgramIr) -> Result<Value, String> {
    let mut tree = ir.ast.serialize(serde_stacker::Serializer::new(serde_json::value::Serializer))
        .map_err(|e| e.to_string())?;
    annotate(&mut tree, &ir.expression_types, &ir.types)?;
    validate_types(&ir.ast, &ir.expression_types)?;
    Ok(tagged(DOMAIN, "tree", tree))
}

/// The wire form of one top-level item of a program whose expression slots start at `slots`.
/// Concatenating the items of a program in order reproduces its `encode` (see `reuse`).
pub(crate) fn encode_item(item: &al_syntax::Item, slots: &[Option<String>], types: &TypeTable) -> Result<Value, String> {
    let mut tree = item.serialize(serde_stacker::Serializer::new(serde_json::value::Serializer))
        .map_err(|e| e.to_string())?;
    annotate(&mut tree, slots, types)?;
    Ok(tree)
}

/// The wire form of the program node without its items: `(prefix, suffix)` around the
/// comma-separated canonical items of `{"agentlang":"ir/v1","tree":…}`.
pub(crate) fn frame(ast: &Program) -> Result<(Vec<u8>, Vec<u8>), String> {
    let empty = al_syntax::Node { kind: al_syntax::FileKind::Program(Vec::new()), span: ast.span.clone(), focus: None,
        cap_locations: None, parts: None, trivia: ast.trivia.clone() };
    let tree = serde_json::to_value(&empty).map_err(|e| e.to_string())?;
    let bytes = crate::canonical(&tagged(DOMAIN, "tree", tree));
    // Object keys are sorted, so the item list precedes the program's trivia.
    let marker = br#""program":["#;
    let at = bytes.windows(marker.len()).position(|w| w == marker).ok_or("no program item list")? + marker.len();
    Ok((bytes[..at].to_vec(), bytes[at..].to_vec()))
}

fn annotate(tree: &mut Value, slots: &[Option<String>], table: &TypeTable) -> Result<(), String> {
    let mut types = slots.iter();
    walk_wire(tree, &mut |node, negated| {
        if node.contains_key("expr") {
            let ty = types
                .next()
                .and_then(Option::as_deref)
                .ok_or("missing expression type")?;
            if !matches!(ty, "void" | "str") && !table.contains_key(ty) {
                return Err(format!("unknown expression type {ty}"));
            }
            literal(node, ty, negated, false)?;
            node.insert("type".into(), ty.into());
        } else if node.contains_key("radix") {
            let value = integer_syntax(node)?;
            encode_integer(node, value);
        }
        Ok(())
    })?;
    if types.next().is_some() {
        return Err("extra expression types".into());
    }
    Ok(())
}

pub(crate) fn decode(value: &Value) -> Result<(Program, Vec<Option<String>>), String> {
    let root = value.as_object().ok_or("expected an IR object")?;
    if root.len() != 2 || root.get("agentlang").and_then(Value::as_str) != Some(DOMAIN) {
        return Err("expected an ir/v1 object with a tree".into());
    }
    let mut tree = root.get("tree").ok_or("missing IR tree")?.clone();
    let mut types = Vec::new();
    walk_wire(&mut tree, &mut |node, negated| {
        if node.contains_key("expr") {
            let Value::String(ty) = node.remove("type").ok_or("missing expression type")? else {
                return Err("expected an expression type name".into());
            };
            literal(node, &ty, negated, true)?;
            types.push(Some(ty));
        } else if node.contains_key("radix") {
            let value = integer_wire(node)?;
            restore_integer(node, value)?;
        }
        Ok(())
    })?;
    let ast = Program::deserialize(serde_stacker::Deserializer::new(tree)).map_err(|e| e.to_string())?;
    validate_types(&ast, &types)?;
    Ok((ast, types))
}

// Named children that can contain expressions follow source order, not JSON key order.
const SOURCE_KEYS: [&str; 8] = ["cond", "then", "otherwise", "iter", "body", "place", "value", "arms"];

fn walk_wire(
    value: &mut Value,
    visit: &mut impl FnMut(&mut Map<String, Value>, bool) -> Result<(), String>,
) -> Result<(), String> {
    walk_node(value, false, [0; 3], visit)
}

fn walk_node(
    value: &mut Value,
    negated: bool,
    mut depth: [u8; 3],
    visit: &mut impl FnMut(&mut Map<String, Value>, bool) -> Result<(), String>,
) -> Result<(), String> {
    match value {
        Value::Object(node) => {
            // These are syntax hash references, never abbreviation requests in an artifact.
            if node
                .get("base")
                .into_iter()
                .chain(node.get("hash").filter(|hash| !hash.is_null()))
                .any(|hash| !hash.as_str().is_some_and(full_hash))
            {
                return Err("unresolved or invalid hash reference".into());
            }
            // Match arm lists and else-if links each consume a block nesting level in syntax.
            depth[0] += u8::from(node.contains_key("expr"));
            depth[1] += u8::from(node.contains_key("type_kind"));
            depth[2] += u8::from(node.get("kind").is_some_and(Value::is_array)
                || node.get("if").and_then(|branch| branch.get("kind")).is_some());
            if depth.into_iter().any(|d| d > 128) {
                return Err("IR syntax nested too deeply".into());
            }
            visit(node, negated)?;
            match node.get("expr").and_then(Value::as_str) {
                Some("integer" | "float") => return Ok(()),
                Some("unary") => {
                    let Some([operator, operand]) = node
                        .get_mut("value")
                        .and_then(Value::as_array_mut)
                        .map(Vec::as_mut_slice)
                    else {
                        return Err("invalid unary expression".into());
                    };
                    return walk_node(operand, operator.as_str() == Some("neg"), depth, visit);
                }
                _ => {}
            }
            for key in SOURCE_KEYS {
                if let Some(child) = node.get_mut(key) {
                    walk_node(child, false, depth, visit)?;
                }
            }
            for (key, child) in node {
                if !SOURCE_KEYS.contains(&key.as_str()) {
                    walk_node(child, negated && key == "kind", depth, visit)?;
                }
            }
        }
        Value::Array(values) => {
            for child in values {
                walk_node(child, false, depth, visit)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn validate_types(ast: &Program, slots: &[Option<String>]) -> Result<(), String> {
    let mut types = slots.iter();
    let mut index = 0;
    let mut error = None;
    expressions(ast, |expr| {
        let ty = types.next().and_then(Option::as_deref).unwrap_or_default();
        index += 1;
        if error.is_some() {
            return;
        }
        if let ExprKind::ContextRepeat(_) = expr.kind {
            // Preorder: the one child is the next slot. The parent records the resolved
            // concrete array of that element; the extent is never `_` (§10.3).
            let child = slots.get(index).and_then(Option::as_deref).unwrap_or_default();
            if !context_array(ty, child) {
                error = Some(format!("invalid contextual repeat type {ty:?} for element {child:?}"));
            }
            return;
        }
        use ExprKind::{Array, Bool, Call, Cast, None as NoneExpr, Repeat, Some as SomeExpr, String, Struct, Variant, VariantPayload};
        let valid = match &expr.kind {
            Bool(_) => ty == "bool",
            String(_) => ty == "str",
            Cast { ty: target, .. } => ty == type_name(target),
            Struct { name, .. } => name == ty,
            Variant(named, _) | VariantPayload(named, ..) => named.hash.as_ref().map_or_else(
                || named.name == ty,
                |hash| ty.strip_prefix(&named.name).and_then(|t| t.strip_prefix('#')) == Some(hash.as_str()),
            ),
            Array(_) | Repeat(..) => ty.starts_with('['),
            SomeExpr(_) | NoneExpr => ty.starts_with("Option<"),
            Call(..) => !ty.is_empty(),
            _ => !matches!(ty, "" | "void" | "str"),
        };
        if !valid {
            error = Some(format!("invalid expression type {ty:?}"));
        }
    });
    if let Some(error) = error {
        Err(error)
    } else if types.next().is_some() {
        Err("extra expression types".into())
    } else {
        Ok(())
    }
}

/// `ty` is `[child; N]` with a canonical positive decimal extent.
fn context_array(ty: &str, child: &str) -> bool {
    let Some((elem, count)) = ty.strip_prefix('[').and_then(|t| t.strip_suffix(']')).and_then(|t| t.rsplit_once("; ")) else {
        return false;
    };
    !child.is_empty() && !matches!(child, "void" | "str") && elem == child
        && !count.starts_with('0') && count.parse::<u64>().is_ok_and(|n| n > 0)
}

fn object(value: Option<&mut Value>) -> Result<&mut Map<String, Value>, String> {
    value
        .and_then(Value::as_object_mut)
        .ok_or_else(|| "expected an IR object".into())
}

fn literal(
    node: &mut Map<String, Value>,
    ty: &str,
    negated: bool,
    decoding: bool,
) -> Result<(), String> {
    match node.get("expr").and_then(Value::as_str) {
        Some("integer") => {
            let node = object(node.get_mut("value"))?;
            let value = if decoding { integer_wire(node)? } else { integer_syntax(node)? };
            if suffix(node)?.is_some_and(|suffix| suffix != ty) || value > int_max(ty, negated)? {
                return Err(format!("integer literal does not fit {ty}"));
            }
            if decoding {
                restore_integer(node, value)?;
            } else {
                encode_integer(node, value);
            }
        }
        Some("float") => {
            let node = object(node.get_mut("value"))?;
            if suffix(node)?.is_some_and(|suffix| suffix != ty) {
                return Err(format!("float suffix does not match {ty}"));
            }
            if decoding { restore_float(node, ty)? } else { encode_float(node, ty)? }
        }
        _ => {}
    }
    Ok(())
}

fn suffix(node: &Map<String, Value>) -> Result<Option<&str>, String> {
    match node.get("suffix") {
        Some(Value::String(suffix)) => Ok(Some(suffix)),
        Some(Value::Null) => Ok(None),
        _ => Err("invalid literal suffix".into()),
    }
}

fn radix(node: &Map<String, Value>) -> Result<u32, String> {
    match node.get("radix").and_then(Value::as_str) {
        Some("binary") => Ok(2),
        Some("decimal") => Ok(10),
        Some("hex") => Ok(16),
        _ => Err("invalid integer radix".into()),
    }
}

fn int_max(ty: &str, negated: bool) -> Result<u64, String> {
    let (signed, width) = match ty {
        "i8" => (true, 8),
        "i16" => (true, 16),
        "i32" => (true, 32),
        "i64" => (true, 64),
        "u8" => (false, 8),
        "u16" => (false, 16),
        "u32" => (false, 32),
        "u64" | "usize" => (false, 64),
        _ => return Err(format!("invalid integer type {ty:?}")),
    };
    Ok(if signed {
        (1 << (width - 1)) - u64::from(!negated)
    } else {
        u64::MAX >> (64 - width)
    })
}

fn integer_syntax(node: &Map<String, Value>) -> Result<u64, String> {
    let digits = node.get("digits").and_then(Value::as_str).ok_or("missing integer digits")?;
    if digits.len() > 1 && digits.starts_with('0') || !lower_hex(digits) {
        return Err("invalid integer digits".into());
    }
    u64::from_str_radix(digits, radix(node)?).map_err(|_| "integer literal out of range".into())
}

fn integer_wire(node: &Map<String, Value>) -> Result<u64, String> {
    node.get("value").and_then(Value::as_u64).ok_or_else(|| "invalid integer value".into())
}

fn encode_integer(node: &mut Map<String, Value>, value: u64) {
    node.remove("digits");
    node.insert("value".into(), value.into());
}

fn restore_integer(node: &mut Map<String, Value>, value: u64) -> Result<(), String> {
    if node.len() != 3 {
        return Err("invalid integer fields".into());
    }
    if let Some(suffix) = suffix(node)? {
        int_max(suffix, false)?;
    }
    let digits = match radix(node)? {
        2 => format!("{value:b}"),
        16 => format!("{value:x}"),
        _ => value.to_string(),
    };
    node.remove("value");
    node.insert("digits".into(), digits.into());
    Ok(())
}

fn lower_hex(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn full_hash(value: &str) -> bool {
    value.len() == 64 && lower_hex(value)
}

fn float_bits(decimal: &str, ty: &str) -> Result<String, String> {
    let nonzero = decimal.split('e').next().unwrap_or_default().bytes().any(|b| matches!(b, b'1'..=b'9'));
    match ty {
        "f32" => {
            if let Ok(value) = decimal.parse::<f32>()
                && value.is_finite() && !value.is_sign_negative() && (value != 0.0 || !nonzero)
            {
                return Ok(format!("{:08x}", value.to_bits()));
            }
        }
        "f64" => {
            if let Ok(value) = decimal.parse::<f64>()
                && value.is_finite() && !value.is_sign_negative() && (value != 0.0 || !nonzero)
            {
                return Ok(format!("{:016x}", value.to_bits()));
            }
        }
        _ => return Err(format!("invalid float type {ty:?}")),
    }
    Err(format!("float literal does not fit {ty}"))
}

fn float_from_bits(bits: &str, ty: &str, suffix: Option<&str>) -> Result<String, String> {
    if !lower_hex(bits) {
        return Err("invalid float bits".into());
    }
    let raw = u64::from_str_radix(bits, 16).map_err(|_| "invalid float bits")?;
    let decimal = match (ty, bits.len()) {
        ("f32", 8) => {
            let value = f32::from_bits(raw as u32);
            if !value.is_finite() || value.is_sign_negative() {
                return Err("invalid float literal bits".into());
            }
            format!("{value:e}")
        }
        ("f64", 16) => {
            let value = f64::from_bits(raw);
            if !value.is_finite() || value.is_sign_negative() {
                return Err("invalid float literal bits".into());
            }
            format!("{value:e}")
        }
        _ => return Err("incorrect float type or bit width".into()),
    };
    canonical_float(&decimal, suffix)
}

fn canonical_float(decimal: &str, suffix: Option<&str>) -> Result<String, String> {
    let (tokens, errors) = al_syntax::lex(format!("{decimal}{}", suffix.unwrap_or_default()), "");
    if errors.is_empty() && tokens.len() == 2
        && let Some(TokenKind::Float(literal)) = tokens.into_iter().next().map(|t| t.kind)
        && literal.suffix.map(|s| s.spelling()) == suffix
    {
        return Ok(literal.decimal);
    }
    Err("invalid float spelling".into())
}

fn encode_float(node: &mut Map<String, Value>, ty: &str) -> Result<(), String> {
    let suffix = suffix(node)?;
    let decimal = node.get("decimal").and_then(Value::as_str).ok_or("missing float literal")?;
    let bits = float_bits(decimal, ty)?;
    let default = float_from_bits(&bits, ty, suffix)?;
    if decimal != default {
        if suffix.is_some() || canonical_float(decimal, suffix)? != decimal {
            return Err("invalid float spelling".into());
        }
        // Contextual precision can round away digits the syntax formatter preserves.
        let presentation = float_presentation(decimal);
        node.insert("presentation".into(), presentation);
    }
    node.remove("decimal");
    node.insert("bits".into(), bits.into());
    Ok(())
}

fn float_presentation(decimal: &str) -> Value {
    let (mantissa, exponent) = decimal.split_once('e').map_or((decimal, None), |(m, e)| (m, Some(e)));
    let (whole, fraction) = mantissa.split_once('.').map_or((mantissa, None), |(w, f)| (w, Some(f)));
    json!([whole, fraction, exponent])
}

fn restore_float(node: &mut Map<String, Value>, ty: &str) -> Result<(), String> {
    if node.len() != 2 + usize::from(node.contains_key("presentation")) {
        return Err("invalid float fields".into());
    }
    let suffix = suffix(node)?;
    let bits = node.get("bits").and_then(Value::as_str).ok_or("missing float bits")?;
    let default = float_from_bits(bits, ty, suffix)?;
    let decimal = if let Some(presentation) = node.get("presentation") {
        let [Value::String(whole), fraction, exponent] = presentation.as_array().map(Vec::as_slice).unwrap_or_default() else {
            return Err("invalid float presentation".into());
        };
        let mut decimal = whole.clone();
        for (marker, part) in [('.', fraction), ('e', exponent)] {
            match part {
                Value::String(part) => {
                    decimal.push(marker);
                    decimal.push_str(part);
                }
                Value::Null => {}
                _ => return Err("invalid float presentation".into()),
            }
        }
        if suffix.is_some() || decimal == default || canonical_float(&decimal, suffix)? != decimal
            || float_bits(&decimal, ty)? != bits
            || float_presentation(&decimal) != *presentation
        {
            return Err("float presentation disagrees with literal bits".into());
        }
        decimal
    } else {
        default
    };
    node.remove("bits");
    node.remove("presentation");
    node.insert("decimal".into(), decimal.into());
    Ok(())
}

#[cfg(test)]
pub(crate) fn body_hashes(ir: &ProgramIr) -> Result<BTreeMap<String, String>, String> {
    body_hashes_from_wire(encode(ir)?, &ir.types)
}

pub(crate) fn body_hashes_from_wire(
    mut wire: Value,
    types: &TypeTable,
) -> Result<BTreeMap<String, String>, String> {
    let kind = &mut wire["tree"]["kind"];
    let mut hashes = BTreeMap::new();
    let mut invariants = 0;
    if let Some(items) = kind.get_mut("program").and_then(Value::as_array_mut) {
        for item in items {
            let kind = &mut item["kind"];
            if let Some(function) = kind.get_mut("function") {
                add_function(&mut hashes, function, types)?;
            } else if let Some(cell) = kind.get_mut("cell") {
                for member in cell["members"].as_array_mut().ok_or("invalid cell members")? {
                    add_invariant(&mut hashes, &mut invariants, &mut member["kind"], types)?;
                }
            }
        }
    } else if let Some(patch) = kind.get_mut("patch") {
        for item in patch["kind"]["items"].as_array_mut().ok_or("invalid patch items")? {
            let kind = &mut item["kind"];
            if let Some(function) = kind.get_mut("function") {
                add_function(&mut hashes, function, types)?;
            } else if let Some(member) = kind.get_mut("member") {
                add_invariant(&mut hashes, &mut invariants, member, types)?;
            }
        }
    }
    Ok(hashes)
}

/// The body hashes contributed by one encoded item; `invariants` numbers the cell's invariants.
pub(crate) fn item_body_hashes(item: &Value, invariants: &mut usize, types: &TypeTable,
    hashes: &mut BTreeMap<String, String>) -> Result<(), String>
{
    let kind = &item["kind"];
    if let Some(function) = kind.get("function") {
        let mut function = function.clone();
        add_function(hashes, &mut function, types)?;
    } else if let Some(cell) = kind.get("cell") {
        for member in cell["members"].as_array().ok_or("invalid cell members")? {
            add_invariant(hashes, invariants, &mut member["kind"].clone(), types)?;
        }
    }
    Ok(())
}

pub(crate) fn validate_program_types(ir: &ProgramIr) -> Result<(), String> {
    for ty in ir.expression_types.iter().flatten() {
        if !matches!(ty.as_str(), "void" | "str") && !ir.types.contains_key(ty) {
            return Err(format!("unknown expression type {ty}"));
        }
    }
    validate_types(&ir.ast, &ir.expression_types)
}

fn add_function(hashes: &mut BTreeMap<String, String>, function: &mut Value, types: &TypeTable) -> Result<(), String> {
    let name: QName = serde_json::from_value(function["signature"]["name"].take()).map_err(|e| e.to_string())?;
    hashes.insert(qname(&name), body_hash(function["body"].take(), types)?);
    Ok(())
}

fn add_invariant(
    hashes: &mut BTreeMap<String, String>,
    index: &mut usize,
    member: &mut Value,
    types: &TypeTable,
) -> Result<(), String> {
    if let Some(expr) = member.get_mut("invariant") {
        hashes.insert(format!("@{index}"), body_hash(expr.take(), types)?);
        *index += 1;
    }
    Ok(())
}

fn body_hash(body: Value, types: &TypeTable) -> Result<String, String> {
    Ok(hash(&body_preimage(body, types)?))
}

fn body_preimage(mut body: Value, types: &TypeTable) -> Result<Value, String> {
    semantic(&mut body, types)?;
    Ok(tagged("fn_body/v1", "body", body))
}

fn semantic(value: &mut Value, types: &TypeTable) -> Result<(), String> {
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        semantic_node(value, types)?;
        match value {
            Value::Object(node) => pending.extend(node.values_mut().rev()),
            Value::Array(values) => pending.extend(values.iter_mut().rev()),
            _ => {}
        }
    }
    Ok(())
}

fn semantic_node(value: &mut Value, types: &TypeTable) -> Result<(), String> {
    if let Some(kind) = value.get_mut("kind") {
        if kind.get("type_kind").is_some() {
            walk_wire(value, &mut |node, _| {
                if node.contains_key("radix") {
                    let value = integer_wire(node)?;
                    restore_integer(node, value)?;
                }
                Ok(())
            })?;
            let ty: Type = serde_json::from_value(value.take()).map_err(|e| e.to_string())?;
            *value = match &ty.kind {
                TypeKind::Named(named) => named_hash(types, named)?,
                _ => type_hash(types, &type_name(&ty))?,
            }.into();
            return Ok(());
        }
        *value = kind.take();
    }
    if let Value::Object(node) = value {
        if let Some(ty) = node.get_mut("type") {
            *ty = type_hash(types, ty.as_str().ok_or("invalid type slot")?)?.into();
        }
        if node.contains_key("radix") {
            *value = node.remove("value").ok_or("missing integer value")?;
            return Ok(());
        }
        match node.get("expr").or_else(|| node.get("pattern")).and_then(Value::as_str) {
            Some("float") => {
                let bits = object(node.get_mut("value"))?.remove("bits").ok_or("missing float bits")?;
                node.insert("value".into(), bits);
            }
            Some("call") => {
                let callee = &mut node.get_mut("value").ok_or("missing call arguments")?[0];
                let name: QName = serde_json::from_value(callee.take()).map_err(|e| e.to_string())?;
                *callee = qname(&name).into();
            }
            Some("variant" | "variant_payload") => {
                let old = &mut node.get_mut("value").ok_or("missing variant arguments")?[0];
                let name: NamedType = serde_json::from_value(old.take()).map_err(|e| e.to_string())?;
                *old = named_hash(types, &name)?.into();
            }
            Some("struct") => {
                // The result type already identifies the struct by hash.
                object(node.get_mut("value"))?.remove("name");
            }
            _ => {}
        }
    }
    Ok(())
}

fn named_hash(types: &TypeTable, name: &NamedType) -> Result<String, String> {
    if let Some(hash) = &name.hash {
        if !full_hash(hash) {
            return Err("unresolved old type hash".into());
        }
        Ok(hash.clone())
    } else {
        type_hash(types, &name.name)
    }
}

fn type_hash(types: &TypeTable, name: &str) -> Result<String, String> {
    if matches!(name, "void" | "str") {
        return Ok(scalar_hash(name));
    }
    types
        .get(name)
        .map(|ty| ty.type_hash.clone())
        .ok_or_else(|| format!("unknown type {name}"))
}

#[cfg(test)]
mod tests;
