//! The output contract of DESIGN.md §8.3: one JSON envelope on stdout with `--json`, concise text
//! otherwise, and the fixed exit codes.

use std::collections::HashMap;
use std::io::{self, Write};
use std::path::PathBuf;

use zorn_syntax::Diagnostic;
use zorn_syntax::diag::Severity;
use serde::ser::{Serialize, SerializeMap, Serializer};
use serde_json::value::RawValue;
use serde_json::{Map, Value, json};

/// Success.
pub const EXIT_OK: u8 = 0;
/// Verification or compile diagnostics, including those returned by a managed supervisor.
pub const EXIT_DIAGNOSTICS: u8 = 1;
/// Usage error.
pub const EXIT_USAGE: u8 = 2;
/// Target not found or transport failure (also internal errors).
pub const EXIT_TARGET: u8 = 3;
/// The process refused the request or rolled it back, and continues unchanged.
pub const EXIT_REFUSED: u8 = 4;

/// A failed command: the `error` object of the envelope and the exit code.
#[derive(Debug, Clone)]
pub struct Failure {
    pub exit: u8,
    pub code: String,
    pub message: String,
    pub details: Value,
}

impl Failure {
    pub fn new(exit: u8, code: impl Into<String>, message: impl Into<String>, details: Value) -> Self {
        Failure { exit, code: code.into(), message: message.into(), details }
    }

    pub fn with_detail(mut self, key: &str, value: Value) -> Self {
        if !self.details.is_object() { self.details = json!({}); }
        self.details[key] = value;
        self
    }

    pub fn usage(message: impl Into<String>, usage: &str) -> Self {
        Failure::new(EXIT_USAGE, "E_USAGE", message, json!({"usage": usage}))
    }

    pub fn io(path: impl Into<PathBuf>, action: &str, e: &io::Error) -> Self {
        let path = path.into();
        Failure::new(EXIT_TARGET, "E_IO", format!("cannot {action} {}: {e}", path.display()),
            json!({"path": path, "action": action, "os_error": e.to_string()}))
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Failure::new(EXIT_TARGET, "E_INTERNAL", message, json!({}))
    }

    /// A transport failure. It never claims that the server did or did not act on the request.
    pub fn transport(message: impl Into<String>, details: Value) -> Self {
        Failure::new(EXIT_TARGET, "E_TRANSPORT", message, details)
    }

    /// Compiler diagnostics stopped the command: the error names the first error diagnostic.
    pub fn diagnostics(diagnostics: &[Diagnostic]) -> Self {
        let errors: Vec<_> = diagnostics.iter().filter(|d| d.severity == Severity::Error).collect();
        let first = errors.first();
        let code = first.map_or("E_INTERNAL", |d| d.code);
        let message = match (errors.len(), first) {
            (1, Some(d)) => d.message.clone(),
            (n, Some(d)) => format!("{} (and {} more error{})", d.message, n - 1, if n == 2 { "" } else { "s" }),
            _ => "verification failed without a diagnostic".into(),
        };
        Failure::new(EXIT_DIAGNOSTICS, code, message, json!({"errors": errors.len()}))
    }
}

/// A successful command: the `result` object and an optional human rendering of it.
pub struct Success {
    pub result: Value,
    pub human: Option<String>,
    /// Print `human` byte for byte, without the line terminator that text mode otherwise adds:
    /// the output is an artifact (canonical `ir.json` or `.zorn`) whose bytes are hashed (§3).
    pub verbatim: bool,
    /// Top-level fields of `result` whose JSON is the host's bytes, written unchanged in place
    /// of the parsed value: a typed value keeps its struct fields in declaration order (§8.7).
    pub kept: Vec<(String, Box<RawValue>)>,
    /// The process exit status: `EXIT_OK`, or the status a run-once program chose (§10.6.5).
    pub exit: u8,
}

impl Success {
    pub fn with_human(result: Value, human: impl Into<String>) -> Self {
        Success { result, human: Some(human.into()), verbatim: false, kept: Vec::new(), exit: EXIT_OK }
    }

    /// Text mode prints exactly `bytes`, so redirecting stdout reproduces the artifact.
    pub fn verbatim(result: Value, bytes: impl Into<String>) -> Self {
        Success { result, human: Some(bytes.into()), verbatim: true, kept: Vec::new(), exit: EXIT_OK }
    }

    /// Exits with `status` although the command succeeded: the program's own exit status.
    pub fn with_exit(mut self, status: u8) -> Self {
        self.exit = status;
        self
    }

    /// Writes the result field `key` as `raw` (the same value, as the host encoded it).
    pub fn keeping(mut self, key: &str, raw: Option<Box<RawValue>>) -> Self {
        if let Some(raw) = raw && self.result.get(key).is_some() { self.kept.push((key.to_string(), raw)); }
        self
    }
}

/// An object whose members named in `kept` are written as their raw JSON; everything else is
/// encoded exactly as `serde_json` encodes the [`Value`].
struct Kept<'a> {
    value: &'a Value,
    kept: &'a [(String, Box<RawValue>)],
}

impl Serialize for Kept<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Some(object) = self.value.as_object().filter(|_| !self.kept.is_empty()) else {
            return self.value.serialize(serializer);
        };
        let mut map = serializer.serialize_map(Some(object.len()))?;
        for (key, value) in object {
            match self.kept.iter().find(|(k, _)| k == key) {
                Some((_, raw)) => map.serialize_entry(key, raw)?,
                None => map.serialize_entry(key, value)?,
            }
        }
        map.end()
    }
}

/// The envelope as `serde_json` writes `envelope`, with the kept fields of `result` spliced in.
fn encode_envelope(envelope: &Map<String, Value>, kept: &[(String, Box<RawValue>)]) -> serde_json::Result<String> {
    struct Envelope<'a>(&'a Map<String, Value>, &'a [(String, Box<RawValue>)]);
    impl Serialize for Envelope<'_> {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            let mut map = serializer.serialize_map(Some(self.0.len()))?;
            for (key, value) in self.0 {
                if key == "result" { map.serialize_entry(key, &Kept { value, kept: self.1 })?; }
                else { map.serialize_entry(key, value)?; }
            }
            map.end()
        }
    }
    serde_json::to_string(&Envelope(envelope, kept))
}

/// `serde_json`'s pretty layout (two-space indent) of the JSON text `text`, changing only
/// whitespace: member order and the spelling of every scalar stay as they are.
pub fn pretty_raw(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    let mut depth = 0usize;
    let mut chars = text.chars().peekable();
    let newline = |out: &mut String, depth: usize| { out.push('\n'); out.push_str(&"  ".repeat(depth)); };
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                out.push('"');
                while let Some(c) = chars.next() {
                    out.push(c);
                    if c == '\\' { if let Some(e) = chars.next() { out.push(e); } } else if c == '"' { break; }
                }
            }
            '{' | '[' => {
                out.push(c);
                while chars.peek().is_some_and(|c| c.is_ascii_whitespace()) { chars.next(); }
                if matches!(chars.peek(), Some('}' | ']')) { out.push(chars.next().unwrap_or(c)); continue; }
                depth += 1;
                newline(&mut out, depth);
            }
            '}' | ']' => { depth = depth.saturating_sub(1); newline(&mut out, depth); out.push(c); }
            ',' => { out.push(','); newline(&mut out, depth); }
            ':' => out.push_str(": "),
            c if c.is_ascii_whitespace() => {}
            c => out.push(c),
        }
    }
    out
}

pub type Outcome = Result<Success, Failure>;

/// What every command sees: the global options and the diagnostics collected so far.
pub struct Ctx {
    pub json: bool,
    pub socket_dir: Option<PathBuf>,
    pub diagnostics: Vec<Diagnostic>,
    /// Source text per diagnostic file label, for rendering source lines.
    pub sources: HashMap<String, String>,
    /// The command-line arguments after the first `--`, exactly as given (not necessarily UTF-8).
    pub operands: Vec<std::ffi::OsString>,
    pub(crate) project_input_budget: Option<crate::project_input::InputBudget>,
}

impl Ctx {
    pub fn new(json: bool, socket_dir: Option<PathBuf>) -> Self {
        Ctx { json, socket_dir, diagnostics: Vec::new(), sources: HashMap::new(), operands: Vec::new(),
            project_input_budget: None }
    }

    pub fn add_source(&mut self, label: &str, text: &str) {
        self.sources.insert(label.to_string(), text.to_string());
    }

    /// Adds diagnostics; returns whether any of them is an error.
    pub fn extend(&mut self, diagnostics: impl IntoIterator<Item = Diagnostic>) -> bool {
        let mut error = false;
        for d in diagnostics {
            error |= d.severity == Severity::Error;
            self.diagnostics.push(d);
        }
        error
    }

    pub fn has_errors(&self) -> bool { self.diagnostics.iter().any(|d| d.severity == Severity::Error) }
}

/// The §8.3 envelope of `outcome` as one line of JSON text, with `extra` members added first
/// (an interactive session tags each envelope with its input line).
pub fn envelope_text(ctx: &Ctx, command: &str, outcome: &Outcome, extra: Map<String, Value>) -> String {
    let remote = outcome.as_ref().err().filter(|f| f.exit == EXIT_DIAGNOSTICS)
        .and_then(|f| f.details.get("diagnostics"));
    let mut envelope = extra;
    envelope.insert("ok".into(), Value::Bool(outcome.is_ok()));
    envelope.insert("command".into(), Value::String(command.into()));
    match outcome {
        Ok(s) => { envelope.insert("result".into(), s.result.clone()); }
        Err(f) => {
            envelope.insert("error".into(), json!({"code": f.code, "message": f.message, "details": f.details}));
        }
    }
    let mut diagnostics = remote.cloned().unwrap_or_else(|| json!(&ctx.diagnostics));
    link_topics(&mut diagnostics);
    envelope.insert("diagnostics".into(), diagnostics);
    let kept = outcome.as_ref().map_or(&[][..], |s| &s.kept[..]);
    encode_envelope(&envelope, kept).unwrap_or_else(|_| {
        r#"{"ok":false,"command":"","error":{"code":"E_INTERNAL","message":"cannot encode the result","details":{}},"diagnostics":[]}"#.into()
    })
}

/// Adds `doc: {topic, command}` to each diagnostic whose code has a guide topic (DESIGN.md §8.3).
fn link_topics(diagnostics: &mut Value) {
    for d in diagnostics.as_array_mut().into_iter().flatten() {
        let link = d.get("code").and_then(Value::as_str).and_then(crate::doc::link);
        if let (Some(link), Some(object)) = (link, d.as_object_mut()) { object.insert("doc".into(), link); }
    }
}

/// An intentionally closed pipe is not an error; a failed artifact write is.
pub fn emit(ctx: &Ctx, command: &str, outcome: &Outcome) -> u8 {
    let written = if ctx.json {
        let text = envelope_text(ctx, command, outcome, Map::new());
        let mut out = io::stdout().lock();
        writeln!(out, "{text}").and_then(|()| out.flush())
    } else {
        let mut err = io::stderr().lock();
        for d in &ctx.diagnostics { let _ = write!(err, "{}", render_diagnostic(d, ctx.sources.get(d.span.file.as_ref()))); }
        match outcome {
            Ok(s) => {
                let rendered;
                let text = if let Some(h) = &s.human { h.as_str() } else {
                    rendered = if s.kept.is_empty() { serde_json::to_string_pretty(&s.result).unwrap_or_default() }
                        else { serde_json::to_string(&Kept { value: &s.result, kept: &s.kept }).map(|t| pretty_raw(&t)).unwrap_or_default() };
                    &rendered
                };
                let mut out = io::stdout().lock();
                if s.verbatim || text.ends_with('\n') {
                    out.write_all(text.as_bytes())
                } else if !text.is_empty() {
                    writeln!(out, "{text}")
                } else { Ok(()) }.and_then(|()| out.flush())
            }
            Err(f) if f.exit == EXIT_DIAGNOSTICS && ctx.has_errors() => {
                let n = ctx.diagnostics.iter().filter(|d| d.severity == Severity::Error).count();
                let _ = writeln!(err, "error: {n} error{} reported", if n == 1 { "" } else { "s" });
                Ok(())
            }
            Err(f) => {
                let _ = writeln!(err, "error[{}]: {}", f.code, f.message);
                if let Some(obj) = f.details.as_object() && !obj.is_empty() && f.exit != EXIT_DIAGNOSTICS {
                    let _ = writeln!(err, "  details: {}", serde_json::to_string(&f.details).unwrap_or_default());
                }
                Ok(())
            }
        }
    };
    if let Err(e) = written && e.kind() != io::ErrorKind::BrokenPipe {
        let _ = writeln!(io::stderr().lock(), "error[E_IO]: cannot write stdout: {e}");
        return EXIT_TARGET;
    }
    match outcome { Ok(s) => s.exit, Err(f) => f.exit }
}

/// `severity[CODE]: message`, the location, the source line with a caret underline, and fixes.
pub fn render_diagnostic(d: &Diagnostic, source: Option<&String>) -> String {
    let severity = match d.severity { Severity::Error => "error", Severity::Warning => "warning" };
    let mut out = format!("{severity}[{}]: {}\n  --> {}:{}:{}\n", d.code, d.message, d.span.file, d.span.line, d.span.col);
    if let Some(line) = source.and_then(|s| s.lines().nth(d.span.line.saturating_sub(1))) {
        let number = d.span.line.to_string();
        let pad = " ".repeat(number.len());
        let width = if d.span.end_line == d.span.line { d.span.end_col.saturating_sub(d.span.col).max(1) } else {
            line.chars().count().saturating_sub(d.span.col - 1).max(1)
        };
        // Tabs before the span are kept so the carets line up in any terminal.
        let indent: String = line.chars().chain(std::iter::repeat(' ')).take(d.span.col.saturating_sub(1))
            .map(|c| if c == '\t' { '\t' } else { ' ' }).collect();
        out.push_str(&format!("{pad} |\n{number} | {line}\n{pad} | {indent}{}\n", "^".repeat(width)));
    }
    for fix in &d.fixes {
        let file = if fix.span.file == d.span.file { "" } else { &fix.span.file };
        let sep = if file.is_empty() { "" } else { ":" };
        out.push_str(&format!("  = fix: {} (replace {file}{sep}{}:{} with `{}`)\n", fix.description, fix.span.line, fix.span.col, fix.replacement));
    }
    if let Some(topic) = crate::doc::topic_for_code(d.code) { out.push_str(&format!("  = doc: zorn doc {topic}\n")); }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(text: &str) -> Box<RawValue> { RawValue::from_string(text.into()).unwrap() }

    fn diagnostic(file: &str, line: usize, col: usize, end_col: usize) -> Diagnostic {
        let span = zorn_syntax::Span { file: file.into(), start: 0, end: 0, line, col, end_line: line, end_col };
        Diagnostic { code: "E_TYPE_MISMATCH", severity: Severity::Error, message: "Expected str, found i64".into(), span,
            details: json!({"expected": "str", "found": "i64"}), fixes: vec![] }
    }

    #[test]
    fn human_diagnostic_shows_path_line_excerpt_and_cause() {
        let source = "// greeting\nfn greet() caps [stdout] -> void {\n\tprintln(7);\n}\n".to_string();
        let text = render_diagnostic(&diagnostic("lib/greet.zorn", 3, 10, 11), Some(&source));
        assert_eq!(text, "error[E_TYPE_MISMATCH]: Expected str, found i64\n  --> lib/greet.zorn:3:10\n  |\n3 | \tprintln(7);\n  | \t        ^\n");
        // Without the source text the location is still printed; a line past the end has no excerpt.
        assert_eq!(render_diagnostic(&diagnostic("x.zorn", 9, 1, 2), Some(&source)), "error[E_TYPE_MISMATCH]: Expected str, found i64\n  --> x.zorn:9:1\n");
        assert_eq!(render_diagnostic(&diagnostic("x.zorn", 1, 1, 2), None), "error[E_TYPE_MISMATCH]: Expected str, found i64\n  --> x.zorn:1:1\n");
    }

    #[test]
    fn pretty_raw_matches_serde_layout_and_keeps_member_order() {
        // Keys already in sorted order: exactly serde_json's pretty layout.
        for text in [r#"{"a":[1,2,{}],"b":1,"c":{"x":null,"y":[]}}"#, "[]", "{}", "7", r#"[{"k":"v"}]"#] {
            let value: Value = serde_json::from_str(text).unwrap();
            assert_eq!(pretty_raw(text), serde_json::to_string_pretty(&value).unwrap());
        }
        // Otherwise the same layout with the members in their original order.
        assert_eq!(pretty_raw(r#"{"z":1,"a":{"q":true,"p":[]}}"#), "{\n  \"z\": 1,\n  \"a\": {\n    \"q\": true,\n    \"p\": []\n  }\n}");
        // Structural characters and escapes inside strings are left alone; scalars keep their spelling.
        assert_eq!(pretty_raw(r#"{"k\"{,":"a,b:[]\\","f":1.50e3}"#), "{\n  \"k\\\"{,\": \"a,b:[]\\\\\",\n  \"f\": 1.50e3\n}");
        assert_eq!(pretty_raw("{ \"a\" : [ ] , \"b\":{ } }"), "{\n  \"a\": [],\n  \"b\": {}\n}");
    }

    #[test]
    fn kept_fields_are_spliced_verbatim_and_nothing_else_changes() {
        let result = json!({"value": {"a": 1, "z": 2}, "type": "S", "truncated": false});
        let mut envelope = Map::new();
        envelope.insert("ok".into(), json!(true));
        envelope.insert("command".into(), json!("state"));
        envelope.insert("result".into(), result.clone());
        envelope.insert("diagnostics".into(), json!([]));
        let plain = serde_json::to_string(&Value::Object(envelope.clone())).unwrap();
        assert_eq!(encode_envelope(&envelope, &[]).unwrap(), plain);
        let kept = vec![("value".to_string(), raw(r#"{"z":2,"a":1}"#))];
        assert_eq!(encode_envelope(&envelope, &kept).unwrap(), plain.replace(r#"{"a":1,"z":2}"#, r#"{"z":2,"a":1}"#));
        // A kept field is used only when the result has that member.
        let s = Success::with_human(json!({"type": "S"}), "").keeping("value", Some(raw("1")));
        assert!(s.kept.is_empty());
        let s = Success::with_human(result, "").keeping("value", Some(raw(r#"{"z":2,"a":1}"#)));
        assert_eq!(serde_json::to_string(&Kept { value: &s.result, kept: &s.kept }).unwrap(),
            r#"{"truncated":false,"type":"S","value":{"z":2,"a":1}}"#);
    }
}
