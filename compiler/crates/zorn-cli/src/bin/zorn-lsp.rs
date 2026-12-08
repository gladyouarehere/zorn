//! Standalone editor protocol adapter; the compiler and runtime contracts are unchanged.
#[path = "lsp/text.rs"] mod text;
#[path = "lsp/transport.rs"] mod transport;
#[path = "lsp/workspace.rs"] mod workspace;
#[path = "lsp/navigation.rs"] mod navigation;

use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use serde_json::{Value, json};
use navigation::Navigation;
use workspace::Workspace;

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let flag = args.next();
    if flag.as_deref() == Some(std::ffi::OsStr::new("--help")) {
        println!("Usage: zorn-lsp --project PATH.zornproj\nLanguage Server Protocol over stdin and stdout.");
        return ExitCode::SUCCESS;
    }
    let project = if flag.as_deref() == Some(std::ffi::OsStr::new("--project")) { args.next().map(PathBuf::from) } else { None };
    if project.is_none() || args.next().is_some() {
        eprintln!("Usage: zorn-lsp --project PATH.zornproj");
        return ExitCode::from(2);
    }
    let mut server = Server { workspace: Workspace::new(project.expect("checked argument")), navigation: None, state: State::New };
    match server.run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => { eprintln!("zorn-lsp: {error}"); ExitCode::from(1) }
    }
}

#[derive(PartialEq, Eq)]
enum State { New, Ready, Shutdown }

struct Server {
    workspace: Workspace,
    navigation: Option<Navigation>,
    state: State,
}

impl Server {
    fn run(&mut self) -> io::Result<bool> {
        let stdin = io::stdin();
        let stdout = io::stdout();
        let mut reader = stdin.lock();
        let mut writer = stdout.lock();
        while let Some(bytes) = transport::read_message(&mut reader)? {
            let message: Value = match serde_json::from_slice(&bytes) {
                Ok(value) => value,
                Err(_) => { error(&mut writer, Value::Null, -32700, "Parse error")?; continue; }
            };
            if self.dispatch(&message, &mut writer)? { return Ok(self.state == State::Shutdown); }
        }
        Ok(self.state == State::Shutdown)
    }

    fn refresh(&mut self, writer: &mut impl Write) -> io::Result<()> {
        self.navigation = None;
        for notification in self.workspace.refresh() { transport::write_message(writer, &notification)?; }
        Ok(())
    }

    fn dispatch(&mut self, message: &Value, writer: &mut impl Write) -> io::Result<bool> {
        let id = message.get("id").cloned();
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            if id.is_some() { error(writer, id.unwrap_or(Value::Null), -32600, "Invalid Request")?; }
            return Ok(false);
        };
        let params = message.get("params").unwrap_or(&Value::Null);
        if method == "exit" { return Ok(true); }
        if method == "initialize" {
            if let Some(id) = id {
                if self.state != State::New { error(writer, id, -32600, "Already initialized")?; }
                else {
                    self.state = State::Ready;
                    response(writer, id, json!({"capabilities":{
                        "positionEncoding":"utf-16",
                        "textDocumentSync":{"openClose":true,"change":1,"save":true},
                        "definitionProvider":true,"hoverProvider":true,
                        "documentSymbolProvider":true,"workspaceSymbolProvider":true
                    },"serverInfo":{"name":"zorn-lsp","version":env!("CARGO_PKG_VERSION")}}))?;
                }
            }
            return Ok(false);
        }
        if self.state != State::Ready {
            if let Some(id) = id { error(writer, id, if self.state == State::New {-32002} else {-32600}, "Server is not ready")?; }
            return Ok(false);
        }
        match method {
            "shutdown" => if let Some(id) = id { self.state = State::Shutdown; response(writer, id, Value::Null)?; },
            "initialized" => self.refresh(writer)?,
            "textDocument/didOpen" => {
                let doc = &params["textDocument"];
                if let (Some(uri), Some(value), Some(version)) = (doc["uri"].as_str(), doc["text"].as_str(), doc["version"].as_i64())
                    && self.workspace.set_buffer(uri, value.into(), version, true) { self.refresh(writer)?; }
            }
            "textDocument/didChange" => {
                let doc = &params["textDocument"];
                let changes = params["contentChanges"].as_array();
                if let (Some(uri), Some(version), Some(changes)) = (doc["uri"].as_str(), doc["version"].as_i64(), changes)
                    && changes.len() == 1 && changes[0].get("range").is_none()
                    && let Some(value) = changes[0]["text"].as_str()
                    && self.workspace.set_buffer(uri, value.into(), version, false) { self.refresh(writer)?; }
            }
            "textDocument/didClose" => if let Some(uri) = params["textDocument"]["uri"].as_str() {
                self.workspace.close_buffer(uri);
                self.refresh(writer)?;
            },
            "textDocument/didSave" | "workspace/didChangeWatchedFiles" => self.refresh(writer)?,
            "textDocument/definition" | "textDocument/hover" | "textDocument/documentSymbol" | "workspace/symbol" => {
                let Some(id) = id else { return Ok(false) };
                if self.navigation.is_none() { self.navigation = Some(Navigation::build(&self.workspace.snapshot)); }
                let nav = self.navigation.as_ref().expect("navigation just built");
                let uri = params["textDocument"]["uri"].as_str();
                let value = match method {
                    "workspace/symbol" => nav.symbols(&self.workspace.snapshot, None, params["query"].as_str().unwrap_or("")),
                    "textDocument/documentSymbol" => uri.map_or(Value::Null, |uri| nav.symbols(&self.workspace.snapshot, Some(uri), "")),
                    "textDocument/definition" => uri.map_or(Value::Null, |uri| nav.definition(&self.workspace.snapshot, uri, &params["position"])),
                    _ => uri.map_or(Value::Null, |uri| nav.hover(&self.workspace.snapshot, uri, &params["position"])),
                };
                response(writer, id, value)?;
            }
            _ => if let Some(id) = id { error(writer, id, -32601, "Method not found")?; },
        }
        Ok(false)
    }
}

fn response(writer: &mut impl Write, id: Value, result: Value) -> io::Result<()> {
    transport::write_message(writer, &json!({"jsonrpc":"2.0","id":id,"result":result}))
}
fn error(writer: &mut impl Write, id: Value, code: i32, message: &str) -> io::Result<()> {
    transport::write_message(writer, &json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}))
}
