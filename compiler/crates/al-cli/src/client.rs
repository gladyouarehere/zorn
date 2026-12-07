//! The NDJSON protocol client (DESIGN.md §8.2).

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;

use serde_json::value::RawValue;
use serde_json::{Map, Value, json};

use crate::output::{EXIT_REFUSED, EXIT_TARGET, Failure};
use crate::target::Process;

pub struct Client {
    writer: UnixStream,
    reader: BufReader<UnixStream>,
    socket: String,
    next_id: u64,
    transfers: Vec<Transfer>,
}

/// The bytes of one request and its reply line, each with its newline, as sent and received.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Transfer {
    pub method: String,
    pub sent_bytes: u64,
    pub received_bytes: u64,
}

impl Client {
    pub fn connect(socket: &Path) -> Result<Client, Failure> {
        let stream = UnixStream::connect(socket).map_err(|e| {
            let code = match e.kind() {
                std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => "E_TARGET_NOT_FOUND",
                _ => "E_TRANSPORT",
            };
            Failure::new(EXIT_TARGET, code, format!("cannot connect to {}: {e}", socket.display()),
                json!({"socket": socket, "os_error": e.to_string()}))
        })?;
        let reader = stream.try_clone().map_err(|e| Failure::transport(format!("cannot use the connection: {e}"), json!({"socket": socket})))?;
        Ok(Client { writer: stream, reader: BufReader::new(reader), socket: socket.display().to_string(), next_id: 1, transfers: Vec::new() })
    }

    pub fn to(process: &Process) -> Result<Client, Failure> { Client::connect(&process.socket) }

    /// Every request made on this connection, in order, with its byte counts.
    pub fn transfers(&self) -> &[Transfer] { &self.transfers }

    /// The pid of the process at the other end of the connection (`SO_PEERCRED`).
    pub fn peer_pid(&self) -> std::io::Result<u32> {
        use std::os::fd::AsRawFd;
        let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
        let mut size = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: getsockopt writes at most `size` bytes into `cred`, a valid ucred.
        let rc = unsafe { libc::getsockopt(self.writer.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut cred).cast(), &mut size) };
        if rc < 0 { return Err(std::io::Error::last_os_error()); }
        u32::try_from(cred.pid).ok().filter(|pid| *pid > 0)
            .ok_or_else(|| std::io::Error::other("the peer has no pid"))
    }

    /// Sends one request and returns the raw reply. Every failure to send the request or to read
    /// a complete reply is `E_TRANSPORT`: the request may or may not have taken effect.
    pub fn request(&mut self, method: &str, params: Value) -> Result<Value, Failure> {
        self.request_line(method, params).map(|(value, _)| value)
    }

    /// [`Client::request`], also returning the reply line exactly as the host sent it.
    fn request_line(&mut self, method: &str, params: Value) -> Result<(Value, String), Failure> {
        let id = format!("cli-{}", self.next_id);
        self.next_id += 1;
        let params = if params.is_null() { Value::Object(Map::new()) } else { params };
        let line = json!({"v": 1, "id": id, "method": method, "params": params}).to_string();
        let sent = self.writer.write_all(line.as_bytes()).and_then(|_| self.writer.write_all(b"\n")).and_then(|_| self.writer.flush());
        self.transfers.push(Transfer { method: method.to_string(), sent_bytes: line.len() as u64 + 1, received_bytes: 0 });
        if let Err(e) = sent {
            return Err(Failure::transport(format!("cannot send the {method} request: {e}"),
                json!({"socket": self.socket, "method": method, "sent": false})));
        }
        let mut reply = String::new();
        let unknown = |why: String| Failure::transport(
            format!("{why}; the {method} request was sent and may or may not have taken effect (check with inspect or history)"),
            json!({"socket": self.socket, "method": method, "sent": true, "outcome": "unknown"}));
        let read = self.reader.read_line(&mut reply);
        if let Some(last) = self.transfers.last_mut() { last.received_bytes = reply.len() as u64; }
        match read {
            Ok(0) => return Err(unknown("the process closed the connection before replying".into())),
            Ok(_) if !reply.ends_with('\n') => return Err(unknown("the connection closed in the middle of the reply".into())),
            Ok(_) => {}
            Err(e) => return Err(unknown(format!("cannot read the reply: {e}"))),
        }
        let value: Value = serde_json::from_str(&reply).map_err(|e| unknown(format!("the reply is not valid JSON ({e})")))?;
        let payload_ok = match value["ok"].as_bool() {
            Some(true) => value["result"].is_object() && value.get("error").is_none(),
            Some(false) => {
                let error = &value["error"];
                value.get("result").is_none() && error["code"].is_string() &&
                    error["message"].is_string() && error["details"].is_object()
            }
            None => false,
        };
        if value["v"].as_u64() != Some(1) || value["id"].as_str() != Some(id.as_str()) || !payload_ok {
            return Err(unknown("the reply is not a valid v1 response to this request".into()));
        }
        Ok((value, reply))
    }

    /// Sends a request; an error reply is a refusal (exit 4) carrying the host's code and details.
    pub fn call(&mut self, method: &str, params: Value) -> Result<Value, Failure> {
        let mut reply = self.request(method, params)?;
        if reply["ok"] == true {
            return Ok(reply["result"].take());
        }
        Err(refusal(&reply["error"]))
    }

    /// [`Client::call`], also returning the host's bytes of the result field `key` when the
    /// result has one. Typed values (`state`, `eval`, `exec`) write struct fields in declaration
    /// order (DESIGN.md §8.7), which [`Value`] does not keep: its objects sort their keys, as the
    /// canonical IR requires (§3). The caller passes these bytes through unchanged.
    pub fn call_keeping(&mut self, method: &str, params: Value, key: &str) -> Result<(Value, Option<Box<RawValue>>), Failure> {
        let (mut reply, line) = self.request_line(method, params)?;
        if reply["ok"] != true { return Err(refusal(&reply["error"])); }
        let result = reply["result"].take();
        if result.get(key).is_none() { return Ok((result, None)); }
        let raw = raw_field(&line, &["result", key]).map_err(|e| Failure::internal(
            format!("cannot keep the {key} field of the {method} reply: {e}")))?;
        Ok((result, raw))
    }
}

/// The bytes of the value at `path` (object keys) inside the JSON text `text`; `None` when a
/// member on the path is absent.
pub fn raw_field(text: &str, path: &[&str]) -> Result<Option<Box<RawValue>>, serde_json::Error> {
    let Some((first, rest)) = path.split_first() else { return RawValue::from_string(text.trim().to_string()).map(Some) };
    let mut object: std::collections::HashMap<String, &RawValue> = serde_json::from_str(text)?;
    match object.remove(*first) {
        Some(inner) => raw_field(inner.get(), rest),
        None => Ok(None),
    }
}

/// The host's error object as a failure with exit code 4.
pub fn refusal(error: &Value) -> Failure {
    let code = error["code"].as_str().unwrap_or("E_INTERNAL");
    let message = error["message"].as_str().unwrap_or("the process refused the request");
    let details = error.get("details").filter(|d| d.is_object()).cloned().unwrap_or_else(|| json!({}));
    Failure::new(EXIT_REFUSED, code, message, details)
}

#[cfg(test)]
mod tests {
    use super::raw_field;

    #[test]
    fn raw_field_returns_the_exact_bytes_of_a_nested_member() {
        let line = r#"{"v":1,"id":"cli-1","ok":true,"result":{"type":"S","value":{"z":{"b":1,"a":2.50},"y":[1]}}}"#;
        assert_eq!(raw_field(line, &["result", "value"]).unwrap().unwrap().get(), r#"{"z":{"b":1,"a":2.50},"y":[1]}"#);
        assert!(raw_field(line, &["result", "missing"]).unwrap().is_none());
        assert!(raw_field(line, &["result", "type", "x"]).is_err());
    }
}
