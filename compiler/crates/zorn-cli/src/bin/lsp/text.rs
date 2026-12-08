//! LSP positions use UTF-16 code units; compiler spans use UTF-8 bytes.
use std::path::{Component, Path, PathBuf};
use serde_json::{Value, json};

pub fn path(path: &Path) -> PathBuf {
    if let Ok(path) = path.canonicalize() { return path; }
    let absolute = if path.is_absolute() { path.to_path_buf() } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let mut result = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::ParentDir => { result.pop(); }
            Component::CurDir => {}
            other => result.push(other.as_os_str()),
        }
    }
    result
}

pub fn uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut result = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~') {
            result.push(byte as char);
        } else {
            result.push_str(&format!("%{byte:02X}"));
        }
    }
    result
}

pub fn uri_path(uri: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let rest = uri.strip_prefix("file://")?;
    if rest.contains(['?', '#']) { return None; }
    let rest = if rest.starts_with('/') { rest } else { rest.strip_prefix("localhost").filter(|s| s.starts_with('/'))? };
    let bytes = rest.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let digits = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            decoded.push(u8::from_str_radix(digits, 16).ok()?);
            i += 3;
        } else {
            decoded.push(bytes[i]);
            i += 1;
        }
    }
    if decoded.contains(&0) { return None; }
    Some(path(Path::new(&std::ffi::OsString::from_vec(decoded))))
}

pub fn offset(source: &str, position: &Value) -> Option<usize> {
    let wanted_line = usize::try_from(position.get("line")?.as_u64()?).ok()?;
    let wanted_col = usize::try_from(position.get("character")?.as_u64()?).ok()?;
    let mut line_start = 0;
    for _ in 0..wanted_line {
        line_start += source.get(line_start..)?.find('\n')? + 1;
    }
    let tail = source.get(line_start..)?;
    let line_end = tail.find('\n').unwrap_or(tail.len());
    let line = tail[..line_end].strip_suffix('\r').unwrap_or(&tail[..line_end]);
    let mut units = 0;
    for (byte, ch) in line.char_indices() {
        if units == wanted_col { return Some(line_start + byte); }
        units += ch.len_utf16();
        if units > wanted_col { return None; }
    }
    (units == wanted_col).then_some(line_start + line.len())
}

pub fn position(source: &str, mut byte: usize) -> Value {
    byte = byte.min(source.len());
    while !source.is_char_boundary(byte) { byte -= 1; }
    let prefix = &source[..byte];
    let line = prefix.bytes().filter(|&b| b == b'\n').count();
    let start = prefix.rfind('\n').map_or(0, |i| i + 1);
    let mut line_prefix = &source[start..byte];
    if source.as_bytes().get(byte) == Some(&b'\n') {
        line_prefix = line_prefix.strip_suffix('\r').unwrap_or(line_prefix);
    }
    let character = line_prefix.encode_utf16().count();
    json!({"line":line,"character":character})
}

pub fn range(source: &str, start: usize, end: usize) -> Value {
    json!({"start":position(source, start),"end":position(source, end)})
}

/// Compiler errors can point into an invalid UTF-8 file, before it becomes editor text.
pub fn byte_range(source: &[u8], start: usize, end: usize) -> Value {
    let at = |offset: usize| {
        let mut end = offset.min(source.len());
        if source.get(end) == Some(&b'\n') && end > 0 && source[end - 1] == b'\r' { end -= 1; }
        let prefix = String::from_utf8_lossy(&source[..end]);
        position(&prefix, prefix.len())
    };
    json!({"start":at(start),"end":at(end)})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn utf16_and_uris_round_trip() {
        let source = "a😀é\r\nnext";
        assert_eq!(offset(source, &json!({"line":0,"character":3})), Some(5));
        assert_eq!(offset(source, &json!({"line":0,"character":2})), None);
        assert_eq!(position(source, 7), json!({"line":0,"character":4}));
        assert_eq!(position(source, 8), json!({"line":0,"character":4}));
        assert_eq!(offset(source, &json!({"line":1,"character":2})), Some(11));
        let p = Path::new("/tmp/a b/é.zorn");
        assert_eq!(uri_path(&uri(p)).as_deref(), Some(p));
        assert_eq!(uri_path("file://localhost/tmp/a%20b"), Some(PathBuf::from("/tmp/a b")));
        assert!(uri_path("file://elsewhere/tmp/a").is_none());
    }
}
