use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

// serde_json's default object map is a BTreeMap; strings sort in UTF-8 byte order.
pub(crate) fn canonical(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).expect("JSON values serialize into a Vec")
}

pub(crate) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(crate) fn hash(value: &Value) -> String {
    digest(&canonical(value))
}

// §4.5 permits 128 levels each of blocks, expressions and types on one path.
// In the wire tree, a block level costs at most 5 containers (block, statement list,
// statement node, variant and payload; a match arm list consumes its own level).
// A call argument or struct field costs up to 5 per expression level; an array
// type costs 3 (type node, kind and tuple). Allow 16 for nonrecursive wrappers,
// including the patch and CLI envelopes and leaf payloads.
const MAX_JSON_DEPTH: usize = 16 + 128 * (5 + 5 + 3);

/// Decode IR-format JSON with its container depth bound, rejecting duplicate keys and floats.
/// A language node can occupy several containers, so serde_json's default depth is insufficient.
pub fn parse_json(bytes: &[u8]) -> Result<Value, String> {
    enum Container { Array(Vec<Value>), Object(Map<String, Value>, String) }
    let mut stack = Vec::new();
    let mut cursor = 0;
    let skip = |i: &mut usize| {
        while bytes.get(*i).is_some_and(|c| matches!(c, b' ' | b'\t' | b'\r' | b'\n')) { *i += 1; }
    };
    let quoted = |i: &mut usize| -> Result<String, String> {
        let start = *i;
        if bytes.get(start) != Some(&b'"') { return Err(format!("expected string at {start}")); }
        *i += 1;
        while let Some(&c) = bytes.get(*i) {
            *i += 1;
            match c {
                b'\\' => *i += 1,
                b'"' => return serde_json::from_slice(&bytes[start..*i]).map_err(|e| e.to_string()),
                _ => {}
            }
        }
        Err("unterminated string".into())
    };
    let key = |i: &mut usize| -> Result<String, String> {
        let k = quoted(i)?;
        skip(i);
        if bytes.get(*i) != Some(&b':') { return Err(format!("expected colon at {i}")); }
        *i += 1;
        Ok(k)
    };
    loop {
        skip(&mut cursor);
        let c = *bytes.get(cursor).ok_or("expected JSON value")?;
        let mut v = match c {
            b'{' | b'[' => {
                if stack.len() >= MAX_JSON_DEPTH { return Err("JSON nested too deeply".into()); }
                cursor += 1;
                skip(&mut cursor);
                let object = c == b'{';
                if bytes.get(cursor) == Some(if object { &b'}' } else { &b']' }) {
                    cursor += 1;
                    if object { Value::Object(Map::new()) } else { Value::Array(Vec::new()) }
                } else {
                    stack.push(if object { Container::Object(Map::new(), key(&mut cursor)?) } else { Container::Array(Vec::new()) });
                    continue;
                }
            }
            b'"' => Value::String(quoted(&mut cursor)?),
            _ => {
                let start = cursor;
                while bytes.get(cursor).is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.')) { cursor += 1; }
                let v: Value = serde_json::from_slice(&bytes[start..cursor]).map_err(|e| e.to_string())?;
                if v.is_f64() { return Err("expected integer, not a floating-point JSON number".into()); }
                v
            }
        };
        loop {
            skip(&mut cursor);
            let Some(frame) = stack.last_mut() else {
                return if cursor == bytes.len() { Ok(v) } else { Err("trailing bytes".into()) };
            };
            let close = match frame {
                Container::Array(a) => { a.push(v); b']' }
                Container::Object(o, k) => {
                    if o.insert(std::mem::take(k), v).is_some() { return Err("duplicate JSON key".into()); }
                    b'}'
                }
            };
            match bytes.get(cursor) {
                Some(b',') => {
                    cursor += 1;
                    skip(&mut cursor);
                    if let Container::Object(_, k) = frame { *k = key(&mut cursor)?; }
                    break;
                }
                Some(c) if *c == close => {
                    cursor += 1;
                    v = match stack.pop().unwrap() {
                        Container::Array(a) => Value::Array(a), Container::Object(o, _) => Value::Object(o),
                    };
                }
                _ => return Err(format!("expected comma or closing delimiter at {cursor}")),
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum PrefixError<'a> { Invalid, NoMatch, Ambiguous(Vec<&'a str>) }

/// Resolve an optional `#` followed by 8..=64 lowercase hex digits. Repeated
/// occurrences of the same identity are one candidate, not an ambiguity.
pub fn resolve_prefix<'a>(prefix: &str, hashes: impl IntoIterator<Item = &'a str>)
    -> Result<&'a str, PrefixError<'a>>
{
    let prefix = prefix.strip_prefix('#').unwrap_or(prefix);
    if !(8..=64).contains(&prefix.len()) || !prefix.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err(PrefixError::Invalid);
    }
    let mut candidates: Vec<_> = hashes.into_iter().filter(|h| h.starts_with(prefix)).collect();
    candidates.sort_unstable();
    candidates.dedup();
    match candidates.as_slice() {
        [] => Err(PrefixError::NoMatch), [h] => Ok(*h), _ => Err(PrefixError::Ambiguous(candidates)),
    }
}
