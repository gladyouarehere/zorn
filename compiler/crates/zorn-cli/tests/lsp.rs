//! End-to-end LSP frames exercise the actual executable and unsaved project members.
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use serde_json::{Value, json};

struct Client {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}
impl Client {
    fn new(project: &str) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_zorn-lsp"))
            .args(["--project", project]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        Self { child, input, output }
    }
    fn send(&mut self, value: Value) {
        let bytes = serde_json::to_vec(&value).unwrap();
        write!(self.input, "Content-Length: {}\r\n\r\n", bytes.len()).unwrap();
        self.input.write_all(&bytes).unwrap();
        self.input.flush().unwrap();
    }
    fn read(&mut self) -> Value {
        let mut header = String::new();
        assert_ne!(self.output.read_line(&mut header).unwrap(), 0, "server exited before replying");
        let length: usize = header.trim().strip_prefix("Content-Length: ").unwrap().parse().unwrap();
        header.clear();
        self.output.read_line(&mut header).unwrap();
        assert_eq!(header, "\r\n");
        let mut bytes = vec![0; length];
        self.output.read_exact(&mut bytes).unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }
    fn request(&mut self, id: u32, method: &str, params: Value) -> Value {
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}));
        let result = self.read();
        assert_eq!(result["id"], id);
        result
    }
    fn notify(&mut self, method: &str, params: Value) {
        self.send(json!({"jsonrpc":"2.0","method":method,"params":params}));
    }
    fn refresh(&mut self) -> Vec<Value> {
        (0..3).map(|_| {
            let message = self.read();
            assert_eq!(message["method"], "textDocument/publishDiagnostics");
            message
        }).collect()
    }
    fn finish(mut self) {
        assert_eq!(self.request(99, "shutdown", json!({}))["result"], Value::Null);
        self.notify("exit", json!({}));
        assert!(self.child.wait().unwrap().success());
    }
}
impl Drop for Client {
    fn drop(&mut self) { let _ = self.child.kill(); let _ = self.child.wait(); }
}

fn file_uri(path: &str) -> String {
    let mut uri = String::from("file://");
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~') {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}
fn normalize(value: &mut Value, root: &str) {
    match value {
        Value::String(s) => *s = s.replace(&file_uri(root), "file://$ROOT").replace(root, "$ROOT"),
        Value::Array(values) => for value in values { normalize(value, root); },
        Value::Object(values) => for value in values.values_mut() { normalize(value, root); },
        _ => {}
    }
}
fn params(uri: &str, line: u32, character: usize) -> Value {
    json!({"textDocument":{"uri":uri},"position":{"line":line,"character":character}})
}
fn position(line: &str, needle: &str) -> usize {
    line[..line.find(needle).unwrap()].encode_utf16().count()
}

#[test]
fn multi_file_live_navigation_and_diagnostics_match_golden() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/lsp").canonicalize().unwrap();
    let root = root.to_str().unwrap();
    let project = format!("{root}/app.zornproj");
    let main_uri = file_uri(&format!("{root}/main.zorn"));
    let helper_uri = file_uri(&format!("{root}/helpers.zorn"));
    let math_uri = file_uri(&format!("{root}/lib/math.zorn"));
    let main = std::fs::read_to_string(format!("{root}/main.zorn")).unwrap();
    let math = std::fs::read_to_string(format!("{root}/lib/math.zorn")).unwrap();
    let main_line = main.lines().nth(6).unwrap();
    let mut client = Client::new(&project);
    let mut transcript = vec![client.request(1, "initialize", json!({"capabilities":{}}))];
    client.notify("initialized", json!({}));
    transcript.extend(client.refresh());

    let def = client.request(2, "textDocument/definition", params(&main_uri, 6, position(main_line, "double")));
    assert_eq!(def["result"]["uri"], math_uri);
    transcript.push(def);
    transcript.push(client.request(3, "textDocument/hover", params(&main_uri, 6, position(main_line, "double"))));
    let local_def = client.request(4, "textDocument/definition", params(&helper_uri, 2, 11));
    assert_eq!(local_def["result"]["range"]["start"], json!({"line":1,"character":8}));
    transcript.push(local_def);
    transcript.push(client.request(5, "textDocument/hover", params(&helper_uri, 2, 11)));
    transcript.push(client.request(6, "workspace/symbol", json!({"query":"math"})));
    transcript.push(client.request(7, "textDocument/documentSymbol", json!({"textDocument":{"uri":helper_uri}})));
    let field = client.request(8, "textDocument/definition", params(&main_uri, 6, position(main_line, "state.value") + 6));
    assert_eq!(field["result"]["range"]["start"], json!({"line":2,"character":15}));
    let parameter = client.request(9, "textDocument/definition", params(&main_uri, 6, position(main_line, "state.value")));
    assert_eq!(parameter["result"]["range"]["start"], json!({"line":5,"character":18}));
    assert_eq!(client.request(10, "textDocument/hover", params(&helper_uri, 1, 8))["result"]["contents"]["value"], "u32");
    assert_eq!(client.request(11, "textDocument/hover", params(&helper_uri, 0, 10))["result"]["contents"]["value"], "u32");

    let invalid = main.replace("math::double(state.value)", "true");
    client.notify("textDocument/didOpen", json!({"textDocument":{"uri":main_uri,"languageId":"zorn","version":1,"text":invalid}}));
    let errors = client.refresh();
    let diag = &errors[2]["params"]["diagnostics"][0];
    assert_eq!(diag["code"], "E_TYPE_MISMATCH");
    assert_eq!(diag["range"]["start"]["character"], position(invalid.lines().nth(6).unwrap(), "true"));
    transcript.extend(errors);

    // A parse error must replace, not retain, the previous type error.
    client.notify("textDocument/didChange", json!({"textDocument":{"uri":main_uri,"version":2},"contentChanges":[{"text":"struct"}]}));
    let parse_errors = client.refresh();
    assert_eq!(parse_errors[2]["params"]["diagnostics"][0]["code"], "E_PARSE_UNEXPECTED_TOKEN");
    transcript.extend(parse_errors);

    client.notify("textDocument/didChange", json!({"textDocument":{"uri":main_uri,"version":3},"contentChanges":[{"text":main}]}));
    let restored = client.refresh();
    assert_eq!(restored[2]["params"]["diagnostics"], json!([]));
    transcript.extend(restored);

    // An unsaved library edit is checked together with the root project.
    let invalid_math = math.replace("value + value", "true");
    client.notify("textDocument/didOpen", json!({"textDocument":{"uri":math_uri,"languageId":"zorn","version":4,"text":invalid_math}}));
    let library_errors = client.refresh();
    assert!(library_errors[1]["params"]["diagnostics"].as_array().unwrap().iter().any(|d| d["code"] == "E_TYPE_MISMATCH"));
    transcript.extend(library_errors);
    client.notify("textDocument/didClose", json!({"textDocument":{"uri":math_uri}}));
    transcript.extend(client.refresh());
    client.finish();

    let mut actual = Value::Array(transcript);
    normalize(&mut actual, root);
    let golden = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/lsp/transcript.json");
    let expected: Value = serde_json::from_slice(&std::fs::read(golden).unwrap()).unwrap();
    assert_eq!(actual, expected);
}

#[test]
fn project_errors_clear_and_stale_or_unopened_changes_do_not_replace_buffers() {
    let scratch = zorn_cli::pipeline::Scratch::new("lsp-project").unwrap();
    let spaced = scratch.0.join("project #1");
    std::fs::create_dir(&spaced).unwrap();
    let root = spaced.to_str().unwrap();
    let project = format!("{root}/app.zornproj");
    let project_uri = file_uri(&project);
    let source = format!("{root}/source.zorn");
    let source_uri = file_uri(&source);
    let program = "struct State { value: u32 }\ncell app { state: State; }\nfn app.init() -> State { return State { value: 0u32 }; }\nfn app.step(inout s: State, _dt: f64) -> void { s.value = 1u32; }\n";
    let mut client = Client::new(&project);
    client.request(1, "initialize", json!({"capabilities":{}}));
    client.notify("initialized", json!({}));
    let failed = client.read();
    assert_eq!(failed["params"]["uri"], project_uri);
    assert_eq!(failed["params"]["diagnostics"][0]["code"], "E_IO");

    std::fs::write(&source, program).unwrap();
    std::fs::write(&project, r#"{"format":"zorn.project/v1","sources":["source.zorn"]}"#).unwrap();
    client.notify("workspace/didChangeWatchedFiles", json!({"changes":[]}));
    let cleared = client.read();
    let fresh = client.read();
    assert_eq!(cleared["params"]["uri"], project_uri);
    assert_eq!(cleared["params"]["diagnostics"], json!([]));
    assert_eq!(fresh["params"]["uri"], source_uri);
    assert_eq!(fresh["params"]["diagnostics"], json!([]));

    // A changed but unopened document must not install a speculative overlay.
    client.notify("textDocument/didChange", json!({"textDocument":{"uri":source_uri,"version":1},"contentChanges":[{"text":"struct"}]}));
    assert!(client.request(2, "workspace/symbol", json!({"query":"State"}))["result"].as_array().unwrap().iter().any(|d| d["name"] == "State"));
    client.notify("textDocument/didOpen", json!({"textDocument":{"uri":source_uri,"languageId":"zorn","version":5,"text":program}}));
    assert_eq!(client.read()["params"]["version"], 5);
    client.notify("textDocument/didChange", json!({"textDocument":{"uri":source_uri,"version":4},"contentChanges":[{"text":"struct"}]}));
    assert!(client.request(3, "workspace/symbol", json!({"query":"State"}))["result"].as_array().unwrap().iter().any(|d| d["name"] == "State"));
    client.notify("workspace/didChangeWatchedFiles", json!({"changes":[]}));
    assert_eq!(client.read()["params"]["uri"], source_uri);
    assert!(client.request(4, "workspace/symbol", json!({"query":"State"}))["result"].as_array().unwrap().iter().any(|d| d["name"] == "State"));
    std::fs::write(&source, b"// \xff\n").unwrap();
    client.notify("textDocument/didClose", json!({"textDocument":{"uri":source_uri}}));
    let invalid_utf8 = client.read();
    let diagnostic = &invalid_utf8["params"]["diagnostics"][0];
    assert_eq!(diagnostic["code"], "E_LEX_INVALID_UTF8");
    assert_eq!(diagnostic["range"], json!({"start":{"line":0,"character":3},"end":{"line":0,"character":4}}));
    client.finish();
}
