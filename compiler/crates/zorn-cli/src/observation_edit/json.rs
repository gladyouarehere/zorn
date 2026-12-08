//! Request JSON permits floats, unlike canonical IR; retain the IR decoder's depth and key checks.
use serde_json::{Map, Value};

const MAX_DEPTH: usize = 16 + 128 * (5 + 5 + 3);

enum Container {
    Array(Vec<Value>),
    Object(Map<String, Value>, String),
}

fn skip(bytes: &[u8], cursor: &mut usize) {
    while bytes.get(*cursor).is_some_and(|c| matches!(c, b' ' | b'\t' | b'\r' | b'\n')) {
        *cursor += 1;
    }
}

fn quoted(bytes: &[u8], cursor: &mut usize) -> Option<String> {
    let start = *cursor;
    if bytes.get(start) != Some(&b'"') { return None; }
    *cursor += 1;
    while let Some(&c) = bytes.get(*cursor) {
        *cursor += 1;
        match c {
            b'\\' => *cursor += 1,
            b'"' => return serde_json::from_slice(&bytes[start..*cursor]).ok(),
            _ => {}
        }
    }
    None
}

fn key(bytes: &[u8], cursor: &mut usize) -> Option<String> {
    let name = quoted(bytes, cursor)?;
    skip(bytes, cursor);
    if bytes.get(*cursor) != Some(&b':') { return None; }
    *cursor += 1;
    Some(name)
}

pub(super) fn parse(bytes: &[u8]) -> Option<Value> {
    let mut stack = Vec::new();
    let mut cursor = 0;
    loop {
        skip(bytes, &mut cursor);
        let c = *bytes.get(cursor)?;
        let mut value = match c {
            b'{' | b'[' => {
                if stack.len() >= MAX_DEPTH { return None; }
                cursor += 1;
                skip(bytes, &mut cursor);
                let object = c == b'{';
                if bytes.get(cursor) == Some(if object { &b'}' } else { &b']' }) {
                    cursor += 1;
                    if object { Value::Object(Map::new()) } else { Value::Array(Vec::new()) }
                } else {
                    stack.push(if object {
                        Container::Object(Map::new(), key(bytes, &mut cursor)?)
                    } else {
                        Container::Array(Vec::new())
                    });
                    continue;
                }
            }
            b'"' => Value::String(quoted(bytes, &mut cursor)?),
            _ => {
                let start = cursor;
                while bytes.get(cursor).is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.')) {
                    cursor += 1;
                }
                serde_json::from_slice(&bytes[start..cursor]).ok()?
            }
        };
        loop {
            skip(bytes, &mut cursor);
            let Some(frame) = stack.last_mut() else {
                return (cursor == bytes.len()).then_some(value);
            };
            let close = match frame {
                Container::Array(items) => { items.push(value); b']' }
                Container::Object(members, name) => {
                    if members.insert(std::mem::take(name), value).is_some() { return None; }
                    b'}'
                }
            };
            match bytes.get(cursor) {
                Some(b',') => {
                    cursor += 1;
                    skip(bytes, &mut cursor);
                    if let Container::Object(_, name) = frame { *name = key(bytes, &mut cursor)?; }
                    break;
                }
                Some(c) if *c == close => {
                    cursor += 1;
                    value = match stack.pop()? {
                        Container::Array(items) => Value::Array(items),
                        Container::Object(members, _) => Value::Object(members),
                    };
                }
                _ => return None,
            }
        }
    }
}
