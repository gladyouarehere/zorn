use std::io::{self, BufRead, Write};
use std::path::Path;

use serde::ser::{SerializeMap, Serializer};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, value::RawValue, Value};
use zorn_cli::client::Client;
use zorn_cli::output::{Ctx, Failure, EXIT_DIAGNOSTICS};
use zorn_cli::parameterized_call::{Argument, PreparedCall};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    #[serde(deserialize_with = "integer")]
    frame: u64,
    #[serde(deserialize_with = "integer")]
    x: i64,
    #[serde(deserialize_with = "integer")]
    y: i64,
}

fn integer<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: std::str::FromStr,
{
    let raw = Box::<RawValue>::deserialize(deserializer)?;
    let token = if raw.get() == "-0" { "0" } else { raw.get() };
    token.parse().map_err(|_| serde::de::Error::custom("expected an in-range integer"))
}

fn parse_request(line: &str) -> Result<Request, Failure> {
    if !line.trim_start().starts_with('{') {
        return Err(Failure::new(EXIT_DIAGNOSTICS, "E_BAD_REQUEST", "request must be a JSON object", json!({})));
    }
    serde_json::from_str(line).map_err(|e| Failure::new(
        EXIT_DIAGNOSTICS, "E_CALL_ARG", format!("invalid pick request: {e}"), json!({}),
    ))
}

// Only the typed value needs the host's raw encoding; the rest of the result is ordinary JSON.
struct ResultWithRaw<'a> {
    result: &'a Value,
    raw: Option<&'a RawValue>,
}

impl Serialize for ResultWithRaw<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Some(raw) = self.raw else { return self.result.serialize(serializer) };
        let Some(fields) = self.result.as_object() else { return self.result.serialize(serializer) };
        let mut map = serializer.serialize_map(Some(fields.len()))?;
        for (key, value) in fields {
            if key == "value" { map.serialize_entry(key, raw)?; }
            else { map.serialize_entry(key, value)?; }
        }
        map.end()
    }
}

fn response(out: &mut impl Write, result: Result<(Value, Option<Box<RawValue>>), Failure>) -> io::Result<()> {
    match result {
        Ok((result, raw)) => {
            out.write_all(b"{\"ok\":true,\"result\":")?;
            serde_json::to_writer(&mut *out, &ResultWithRaw { result: &result, raw: raw.as_deref() })?;
            out.write_all(b"}\n")?;
        }
        Err(error) => {
            serde_json::to_writer(&mut *out, &json!({"ok": false, "error": {
                "code": error.code, "message": error.message, "details": error.details
            }}))?;
            out.write_all(b"\n")?;
        }
    }
    out.flush()
}

fn run() -> Result<(), String> {
    let mut args = std::env::args_os();
    let program = args.next().unwrap_or_default();
    let socket = args.next().ok_or_else(|| format!("usage: {} <host-socket>", Path::new(&program).display()))?;
    if args.next().is_some() {
        return Err(format!("usage: {} <host-socket>", Path::new(&program).display()));
    }
    let mut client = Client::connect(Path::new(&socket))
        .map_err(|e| format!("connecting to host: {}: {}", e.code, e.message))?;
    let mut ctx = Ctx::new(false, None);
    let prepared = PreparedCall::prepare(&mut ctx, &mut client, "pick")
        .map_err(|e| format!("preparing pick: {}: {} (details: {})", e.code, e.message, e.details))?;

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut input = stdin.lock();
    let mut output = stdout.lock();
    let operation = (|| -> io::Result<()> {
        output.write_all(b"{\"ready\":true}\n")?;
        output.flush()?;
        let mut line = String::new();
        loop {
            line.clear();
            if input.read_line(&mut line)? == 0 { break; }
            let result = parse_request(&line).and_then(|request| prepared.run(&mut client, &[
                Argument::U64(request.frame), Argument::I64(request.x), Argument::I64(request.y),
            ], None));
            response(&mut output, result)?;
        }
        Ok(())
    })();
    let release = prepared.release(&mut client);
    if let Err(e) = release {
        return Err(format!("releasing pick: {}: {} (details: {})", e.code, e.message, e.details));
    }
    operation.map_err(|e| format!("frontend I/O: {e}"))
}

fn main() {
    if let Err(message) = run() {
        let _ = writeln!(io::stderr().lock(), "{message}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_exact_and_integer_typed() {
        assert!(parse_request(r#"{"frame":18446744073709551615,"x":-9223372036854775808,"y":9223372036854775807}"#).is_ok());
        let zero = parse_request(r#"{"frame":-0,"x":-0,"y":-0}"#).unwrap();
        assert_eq!((zero.frame, zero.x, zero.y), (0, 0, 0));
        for bad in [r#"[1,2,3]"#, r#"{"frame":1,"x":2,"y":3,"x":4}"#,
            r#"{"frame":1,"x":2,"y":3,"z":4}"#, r#"{"frame":1.0,"x":2,"y":3}"#,
            r#"{"frame":-1,"x":2,"y":3}"#, r#"{"frame":1,"x":9223372036854775808,"y":3}"#,
            r#"{"frame":1,"x":"2","y":3}"#, r#"{"frame":1,"x":2}"#] {
            assert!(parse_request(bad).is_err(), "accepted {bad}");
        }
    }

    #[test]
    fn success_preserves_host_value_order() {
        let mut out = Vec::new();
        let raw = RawValue::from_string(r#"{"z":1,"a":{"y":2,"b":3}}"#.into()).unwrap();
        response(&mut out, Ok((json!({"value": {"a": 0}, "type": "Pick"}), Some(raw)))).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains(r#""value":{"z":1,"a":{"y":2,"b":3}}"#));
    }
}
