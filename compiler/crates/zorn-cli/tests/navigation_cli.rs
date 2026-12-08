//! Integration tests of `zorn query` (DESIGN.md §8.8.1, A91) against a real host.
//!
//! Fixtures live in `tests/projects/live-navigation-contract/live/`: `v1.zorn` (revision 1),
//! `v2.zorn` (a code-only revision 2 with the same state type), `layout/world.zornproj` (revision 1
//! split across files, with the same `ir_hash` as `v1.zorn`) and `broken.zorn` (a syntax error).
//!
//! Every invocation runs with `--json` and checks the §8.3 envelope and the exit code. Each test
//! gets a private runtime directory, a private index store and a private `$XDG_CACHE_HOME`, so no
//! test writes outside its temporary directory. Hosts are found like every other live CLI test:
//! `$ZORN_HOST`, else `runtime/build/zorn-host` (`make -C runtime`). While the host's
//! profile is not admitted (`E_TARGET_UNSUPPORTED`) the live tests are skipped with a note.

use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_zorn");
const LIVE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/projects/live-navigation-contract/live");

/// The `ir_hash` of `v1.zorn` and of `layout/world.zornproj`.
const V1_HASH: &str = "9768526d215616a41e6bf584c5d23fdc7962deeb507a8d7b166124909e2a0662";
/// The `ir_hash` of `v2.zorn`, and of the live program after `apply` of `v2.zorn` onto `v1.zorn`.
const V2_HASH: &str = "19177cc3011f80b3f5edb9e77004719baebfdf755f37564be6ca5d0d0cf81dde";

fn live(name: &str) -> PathBuf { Path::new(LIVE).join(name) }

fn live_str(name: &str) -> String { live(name).to_str().unwrap().to_string() }

// ---- Harness ------------------------------------------------------------------------------

/// A private directory holding the runtime directory, the cache home and test files. On drop
/// every host started in it is killed and the directory is removed.
struct Tmp {
    dir: PathBuf,
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

impl Tmp {
    fn new(tag: &str) -> Tmp {
        // Socket paths must stay below UNIX_PATH_MAX (108 bytes).
        let base = std::env::temp_dir();
        let base = if base.as_os_str().len() > 40 { PathBuf::from("/tmp") } else { base };
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!("alq-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("rt")).unwrap();
        std::fs::set_permissions(dir.join("rt"), std::fs::Permissions::from_mode(0o700)).unwrap();
        Tmp { dir }
    }

    fn rt(&self) -> PathBuf { self.dir.join("rt") }

    fn path(&self, name: &str) -> PathBuf { self.dir.join(name) }

    /// The `$XDG_CACHE_HOME` every invocation gets unless a test overrides it.
    fn xdg(&self) -> PathBuf { self.dir.join("xdg") }

    /// The index store most tests pass with `--index-dir`.
    fn store(&self) -> PathBuf { self.dir.join("nav") }

    fn store_str(&self) -> String { self.store().to_str().unwrap().to_string() }

    fn run_with(&self, args: &[&str], env: &[(&str, &str)], remove: &[&str]) -> Run {
        let mut cmd = Command::new(BIN);
        cmd.args(args).env("ZORN_RUNTIME_DIR", self.rt()).env("XDG_CACHE_HOME", self.xdg())
            .current_dir(&self.dir).stdin(Stdio::null());
        for (k, v) in env { cmd.env(k, v); }
        for k in remove { cmd.env_remove(k); }
        let out = cmd.output().unwrap();
        Run { code: out.status.code(), stdout: String::from_utf8_lossy(&out.stdout).into(), stderr: String::from_utf8_lossy(&out.stderr).into() }
    }

    /// Runs with `--json` and checks the envelope and the exit code.
    fn json(&self, args: &[&str], exit: i32) -> Value { self.json_with(args, &[], &[], exit) }

    fn json_with(&self, args: &[&str], env: &[(&str, &str)], remove: &[&str], exit: i32) -> Value {
        let mut all = vec!["--json"];
        all.extend_from_slice(args);
        let run = self.run_with(&all, env, remove);
        let v = run.envelope(args[0]);
        if args[0] == "query" { not_unknown(&v); }
        assert_eq!(run.code, Some(exit), "exit code of {args:?}: {}\nstderr: {}", run.stdout, run.stderr);
        v
    }

    /// `zorn query <target> <args...>`: the envelope with the given exit code.
    fn query(&self, target: &str, args: &[&str], exit: i32) -> Value {
        let mut all = vec!["query", target];
        all.extend_from_slice(args);
        self.json(&all, exit)
    }

    /// A successful query against the test's private store; returns `result`.
    fn ask(&self, target: &str, args: &[&str]) -> Value {
        let store = self.store_str();
        let mut all = args.to_vec();
        all.extend_from_slice(&["--index-dir", &store]);
        let v = self.query(target, &all, 0);
        assert_eq!(v["diagnostics"], json!([]), "{v}");
        check_result_shape(&v["result"]);
        v["result"].clone()
    }

    /// A refused query against the test's private store; returns the envelope.
    fn refused(&self, target: &str, args: &[&str], exit: i32, code: &str) -> Value {
        let store = self.store_str();
        let mut all = args.to_vec();
        all.extend_from_slice(&["--index-dir", &store]);
        let v = self.query(target, &all, exit);
        assert_eq!(error_code(&v), code, "{args:?}: {v}");
        v
    }

    /// The `.json` and `.sock` files left in the runtime directory.
    fn leftovers(&self) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(self.rt()) else { return Vec::new() };
        let mut v: Vec<String> = entries.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".json") || n.ends_with(".sock")).collect();
        v.sort();
        v
    }

    fn sidecar_pids(&self) -> Vec<i32> {
        let Ok(entries) = std::fs::read_dir(self.rt()) else { return Vec::new() };
        entries.filter_map(|e| e.ok()).filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let stem = name.strip_suffix(".json")?;
            stem.rsplit_once('-')?.1.parse().ok()
        }).collect()
    }

    fn assert_clean(&self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !self.leftovers().is_empty() && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(20)); }
        assert_eq!(self.leftovers(), Vec::<String>::new(), "files left in the runtime directory");
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        for pid in self.sidecar_pids() {
            if pid == std::process::id() as i32 { continue; }
            // SAFETY: plain kill(2) on a pid recorded by a host this test started.
            unsafe { libc::kill(pid, libc::SIGKILL); }
        }
        // Undo modes a test set on purpose, so removal cannot fail on them.
        let _ = std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o700));
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl Run {
    /// stdout must be exactly one JSON object in the envelope of §8.3.
    fn envelope(&self, command: &str) -> Value {
        let lines: Vec<&str> = self.stdout.lines().collect();
        assert_eq!(lines.len(), 1, "stdout must be one JSON line, got: {:?}\nstderr: {}", self.stdout, self.stderr);
        let v: Value = serde_json::from_str(lines[0]).unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {}", self.stdout));
        let obj = v.as_object().expect("an object");
        assert_eq!(v["command"], json!(command), "{v}");
        assert!(v["ok"].is_boolean() && v["diagnostics"].is_array(), "{v}");
        if v["ok"] == json!(true) {
            assert!(obj.contains_key("result") && !obj.contains_key("error"), "{v}");
        } else {
            assert!(obj.contains_key("error") && !obj.contains_key("result"), "{v}");
            assert!(v["error"]["code"].is_string() && v["error"]["message"].is_string() && v["error"]["details"].is_object(), "{v}");
        }
        assert_eq!(obj.len(), 4, "envelope has exactly ok, command, result|error, diagnostics: {v}");
        v
    }
}

fn error_code(v: &Value) -> &str { v["error"]["code"].as_str().unwrap_or("") }

/// Fails with a clear message while the command does not exist yet.
fn not_unknown(v: &Value) {
    let message = v["error"]["message"].as_str().unwrap_or("");
    if error_code(v) == "E_USAGE" && message.contains("unknown command") {
        panic!("`zorn query` is not implemented in this binary (DESIGN.md §8.8.1): {v}");
    }
}

/// Starts a fixture detached. `None` when the host's profile is not admitted.
fn start(t: &Tmp, file: &str, extra: &[&str]) -> Option<Value> {
    let path = live_str(file);
    let mut args = vec!["--json", "run", path.as_str(), "--detach"];
    args.extend_from_slice(extra);
    let run = t.run_with(&args, &[], &[]);
    let v = run.envelope("run");
    if v["ok"] == json!(true) {
        assert_eq!(run.code, Some(0));
        return Some(v["result"].clone());
    }
    assert_ne!(error_code(&v), "E_HOST_NOT_FOUND", "build the host first (make -C runtime) or set $ZORN_HOST: {v}");
    assert_eq!(run.code, Some(4), "{v}\nstderr: {}", run.stderr);
    assert_eq!(error_code(&v), "E_TARGET_UNSUPPORTED", "{v}");
    None
}

fn skip_note() {
    eprintln!("skipped: the zorn-host profile is not admitted (E_TARGET_UNSUPPORTED); live query tests run once it is");
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn s(v: &Value) -> String { serde_json::to_string(v).unwrap() }

/// The canonical `.zorn` rendering of the live program (`source` with `format: "zorn"`).
fn canonical_source(t: &Tmp, target: &str) -> String {
    let v = t.json(&["source", target], 0);
    v["result"]["text"].as_str().unwrap().to_string()
}

/// The size in bytes of the live `ir.json`, which hashes to the live `ir_hash`.
fn ir_bytes(t: &Tmp, target: &str) -> usize {
    let ir = t.json(&["source", target, "--ir"], 0)["result"]["text"].as_str().unwrap().to_string();
    let live = t.json(&["inspect", target, "--brief"], 0)["result"]["ir_hash"].clone();
    assert_eq!(json!(sha256_hex(ir.as_bytes())), live);
    ir.len()
}

/// What a read-only query must leave untouched on a paused host.
fn snapshot(t: &Tmp, target: &str) -> Value {
    let brief = t.json(&["inspect", target, "--brief"], 0)["result"].clone();
    json!({
        "state": t.json(&["state", target], 0)["result"],
        "history": t.json(&["history", target], 0)["result"],
        "generation": brief["generation"], "tick": brief["tick"], "status": brief["status"], "ir_hash": brief["ir_hash"],
        "steps": brief["timing"]["steps"],
    })
}

fn index_files(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut names: Vec<_> = entries.map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

fn mode_of(path: &Path) -> u32 { std::fs::metadata(path).unwrap().permissions().mode() & 0o777 }

// ---- Result checks --------------------------------------------------------------------------

/// The members every successful query result has, with their types (§8.8.1 "Result").
fn check_result_shape(r: &Value) {
    let obj = r.as_object().unwrap_or_else(|| panic!("result is an object: {r}"));
    for key in ["request", "response", "matches", "index", "transfer", "workspace"] {
        assert!(obj.contains_key(key), "result lacks {key}: {r}");
    }
    let is_context = r["request"]["query"]["kind"] == "symbols" && obj.contains_key("context");
    assert_eq!(obj.len(), if is_context { 7 } else { 6 }, "result members: {r}");

    let request = &r["request"];
    assert_eq!(request["schema"], "zorn.navigation/v1", "{r}");
    assert_eq!(request["base"], r["response"]["base"], "the response echoes the pinned base: {r}");
    check_base(&r["response"]["base"]);

    let index = &r["index"];
    let mut index_keys: Vec<&str> = index.as_object().unwrap().keys().map(String::as_str).collect();
    index_keys.sort_unstable();
    assert_eq!(index_keys, ["accesses", "calls", "definitions", "disk_bytes", "elapsed_us", "ir_hash", "outcome", "previous",
        "publish_error", "published", "recomputed", "rejected", "reused", "units"], "index members: {index}");
    for count in ["accesses", "calls", "definitions", "disk_bytes", "elapsed_us", "reused", "units"] {
        assert!(index[count].is_u64(), "{count}: {index}");
    }
    assert!(index["publish_error"].is_null() || index["publish_error"].is_string(), "{index}");
    assert!(matches!(index["outcome"].as_str(), Some("loaded" | "built" | "updated")), "{index}");
    assert_eq!(index["ir_hash"], r["response"]["base"]["ir_hash"], "{index}");
    assert!(index["rejected"].is_null() || index["rejected"].is_string(), "{index}");
    assert!(index["previous"].is_null() || is_hash(&index["previous"]), "{index}");
    assert!(index["recomputed"].is_array() && index["disk_bytes"].is_u64() && index["published"].is_boolean(), "{index}");
    for def in index["recomputed"].as_array().unwrap() {
        assert!(def["kind"].is_string() && def["name"].is_string() && def.as_object().unwrap().len() == 2, "{index}");
    }
    match index["outcome"].as_str().unwrap() {
        // `rejected` is set when the index needed the IR to be accepted, e.g. its source was damaged.
        "loaded" => assert!(index["previous"].is_null() && index["recomputed"] == json!([]), "{index}"),
        "built" => assert!(index["rejected"].is_string() && index["previous"].is_null(), "{index}"),
        _ => assert!(index["rejected"].is_string() && is_hash(&index["previous"]), "{index}"),
    }

    let transfer = &r["transfer"];
    let requests = transfer["requests"].as_array().unwrap_or_else(|| panic!("transfer.requests: {transfer}"));
    assert!(!requests.is_empty(), "{transfer}");
    assert_eq!(requests[0]["method"], "inspect", "the base comes from one inspect first: {transfer}");
    let (mut sent, mut received) = (0, 0);
    for request in requests {
        assert!(matches!(request["method"].as_str(), Some("inspect" | "source" | "history")), "{transfer}");
        sent += request["sent_bytes"].as_u64().unwrap();
        received += request["received_bytes"].as_u64().unwrap();
        assert!(request["sent_bytes"].as_u64().unwrap() > 0 && request["received_bytes"].as_u64().unwrap() > 0, "{transfer}");
    }
    assert_eq!(requests.iter().filter(|q| q["method"] == "inspect").count(), 1, "exactly one inspect: {transfer}");
    assert!(requests.iter().filter(|q| q["method"] == "source").count() <= 1, "at most one source: {transfer}");
    assert_eq!(transfer["sent_bytes"].as_u64(), Some(sent), "{transfer}");
    assert_eq!(transfer["received_bytes"].as_u64(), Some(received), "{transfer}");
    assert!(transfer["index_bytes_read"].is_u64() && transfer["source_bytes_read"].is_u64(), "{transfer}");
    if index["outcome"] == "loaded" && index["rejected"].is_null() {
        assert_eq!(methods(r), ["inspect"], "a published index needs no source: {transfer}");
    } else {
        assert_eq!(requests.iter().filter(|q| q["method"] == "source").count(), 1, "a rebuild fetches the IR once: {transfer}");
    }

    let matches = r["matches"].as_array().unwrap();
    let response = &r["response"];
    if response.get("text").is_some() {
        assert_eq!(matches.len(), if response["status"] == "ok" { 1 } else { 0 }, "{r}");
    } else {
        assert_eq!(matches.len(), response["items"].as_array().unwrap().len(), "one match per item: {r}");
    }
}

fn is_hash(v: &Value) -> bool {
    v.as_str().is_some_and(|h| h.len() == 64 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

fn check_base(base: &Value) {
    let obj = base.as_object().unwrap_or_else(|| panic!("base: {base}"));
    assert_eq!(obj.len(), 4, "{base}");
    let target = base["target"].as_str().unwrap();
    assert!(target.len() == 33 && target.starts_with('t') && target[1..].bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        "target is t followed by 32 lowercase hex digits: {base}");
    assert!(base["generation"].is_u64() && is_hash(&base["ir_hash"]) && base["commit_id"].is_null(), "{base}");
}

fn methods(r: &Value) -> Vec<String> {
    r["transfer"]["requests"].as_array().unwrap().iter().map(|q| q["method"].as_str().unwrap().to_string()).collect()
}

/// 1-based line and Unicode-scalar column of a byte offset.
fn position(source: &str, byte: usize) -> (u64, u64) {
    assert!(source.is_char_boundary(byte), "offset {byte} is not on a code point boundary");
    let before = &source[..byte];
    let line = before.matches('\n').count() + 1;
    let start = before.rfind('\n').map_or(0, |i| i + 1);
    (line as u64, source[start..byte].chars().count() as u64 + 1)
}

fn span_of(v: &Value) -> (usize, usize) {
    let pair = v.as_array().unwrap_or_else(|| panic!("span: {v}"));
    assert_eq!(pair.len(), 2, "{v}");
    let (a, b) = (pair[0].as_u64().unwrap() as usize, pair[1].as_u64().unwrap() as usize);
    assert!(a <= b, "{v}");
    (a, b)
}

/// The text of a canonical span.
fn text<'a>(source: &'a str, span: &Value) -> &'a str {
    let (a, b) = span_of(span);
    source.get(a..b).unwrap_or_else(|| panic!("span {span} outside the canonical source or not on boundaries"))
}

/// Checks every match against the response and the canonical source. Returns the canonical text
/// of each match.
fn check_matches(r: &Value, source: &str) -> Vec<String> {
    let response = &r["response"];
    let query = &r["request"]["query"];
    let kind = query["kind"].as_str().unwrap();
    let matches = r["matches"].as_array().unwrap();
    let mut texts = Vec::new();
    for (i, m) in matches.iter().enumerate() {
        let obj = m.as_object().unwrap_or_else(|| panic!("match: {m}"));
        assert_eq!(obj.len(), 3, "match has reason, canonical, location: {m}");
        let canonical = &m["canonical"];
        assert_eq!(canonical.as_object().unwrap().len(), 5, "{m}");
        let (a, b) = span_of(&canonical["span"]);
        let (line, column) = position(source, a);
        let (end_line, end_column) = position(source, b);
        assert_eq!((canonical["line"].as_u64(), canonical["column"].as_u64()), (Some(line), Some(column)), "{m}");
        assert_eq!((canonical["end_line"].as_u64(), canonical["end_column"].as_u64()), (Some(end_line), Some(end_column)), "{m}");
        let expected_reason = match kind {
            "symbols" => {
                let name = query["name"].as_str().unwrap();
                if name.contains("::") || name.contains('.') { "qualified_name".to_string() } else { "leaf_name".to_string() }
            }
            "calls" => format!("{}_call", response["items"][i]["role"].as_str().unwrap()),
            "accesses" => format!("{}_{}", response["items"][i]["access"].as_str().unwrap(), response["items"][i]["role"].as_str().unwrap()),
            "snippet" => "declaration".to_string(),
            other => panic!("unexpected query kind {other}"),
        };
        assert_eq!(m["reason"], json!(expected_reason), "{m}");
        if kind != "snippet" {
            assert_eq!(canonical["span"], response["items"][i]["span"], "the match describes its item: {r}");
        }
        texts.push(source[a..b].to_string());
    }
    texts
}

/// Checks the workspace locations: every location's bytes in the named file equal the canonical
/// text. Returns the paths in match order.
fn check_locations(r: &Value, source: &str, root: &Path) -> Vec<String> {
    let mut paths = Vec::new();
    for m in r["matches"].as_array().unwrap() {
        let location = &m["location"];
        assert!(location.is_object(), "a verified workspace maps this span: {m}");
        assert_eq!(location.as_object().unwrap().len(), 2, "{m}");
        let path = location["path"].as_str().unwrap();
        assert!(!path.starts_with('/') && !path.contains('\\') && !path.split('/').any(|c| c == ".." || c == "."), "{m}");
        let bytes = std::fs::read(root.join(path)).unwrap();
        let (a, b) = span_of(&location["span"]);
        assert_eq!(std::str::from_utf8(&bytes[a..b]).unwrap(), text(source, &m["canonical"]["span"]), "{m}");
        paths.push(path.to_string());
    }
    paths
}

fn item_names(r: &Value, field: &str) -> Vec<String> {
    r["response"]["items"].as_array().unwrap().iter().map(|i| i[field]["name"].as_str().unwrap().to_string()).collect()
}

// ---- Tests ----------------------------------------------------------------------------------

#[test]
fn help_lists_query() {
    let t = Tmp::new("help");
    let v = t.json(&["help"], 0);
    let commands = v["result"]["commands"].as_array().unwrap();
    let query = commands.iter().find(|c| c["name"] == "query").unwrap_or_else(|| panic!("help does not list query: {v}"));
    let usage = query["usage"].as_str().unwrap();
    assert!(usage.starts_with("zorn query <target>"), "{usage}");
    for word in ["symbols", "calls", "accesses", "snippet", "context", "--request", "--base", "--ir-hash", "--offset", "--limit",
        "--workspace", "--index-dir"] {
        assert!(usage.contains(word), "usage lacks {word}: {usage}");
    }
    // Usage errors are structured before any connection.
    let v = t.query("absent-cell", &[], 2);
    assert_eq!(error_code(&v), "E_USAGE", "{v}");
}

/// Cold and warm queries on one paused generation, every static query form, context, paging,
/// and the refusals; nothing in the cell changes.
#[test]
fn paused_generation_cold_warm_queries_and_refusals() {
    let t = Tmp::new("paused");
    let Some(started) = start(&t, "v1.zorn", &["--paused"]) else { return skip_note() };
    let id = started["id"].as_str().unwrap().to_string();
    let id = id.as_str();
    assert_eq!(started["ir_hash"], V1_HASH);
    let source = canonical_source(&t, id);
    assert_eq!(source.as_bytes(), std::fs::read(live("v1.zorn")).unwrap(), "v1.zorn is canonical");
    let ir_len = ir_bytes(&t, id);
    let zorn_sha = sha256_hex(source.as_bytes());
    let before = snapshot(&t, id);

    // Cold: the store is created 0700, the IR is fetched once and the index is published.
    assert!(!t.store().exists());
    let cold = t.ask(id, &["symbols", "clamp"]);
    assert_eq!(cold["index"]["outcome"], "built", "{cold}");
    assert!(cold["index"]["rejected"].is_string(), "{cold}");
    assert_eq!(cold["index"]["ir_hash"], V1_HASH);
    assert_eq!(cold["index"]["published"], true);
    assert!(methods(&cold).contains(&"source".to_string()), "{cold}");
    let source_reply = cold["transfer"]["requests"].as_array().unwrap().iter().find(|q| q["method"] == "source").unwrap();
    assert!(source_reply["received_bytes"].as_u64().unwrap() as usize >= ir_len, "the source reply carries the IR: {cold}");
    assert_eq!(mode_of(&t.store()), 0o700, "the store is created 0700");
    let zornnav = t.store().join(format!("{V1_HASH}.zornnav"));
    let zorn = t.store().join(format!("{V1_HASH}.zorn"));
    assert_eq!(index_files(&t.store()), [format!("{V1_HASH}.zorn"), format!("{V1_HASH}.zornnav")], "no temporary files remain");
    assert_eq!(sha256_hex(&std::fs::read(&zorn).unwrap()), zorn_sha, "the store holds the canonical rendering");
    assert_eq!(cold["index"]["disk_bytes"].as_u64(), Some(std::fs::metadata(&zornnav).unwrap().len()));
    assert_eq!(cold["workspace"], Value::Null);
    let base = cold["response"]["base"].clone();
    assert_eq!(base["ir_hash"], V1_HASH);
    assert_eq!(base["generation"], 1);
    let target = base["target"].as_str().unwrap().to_string();
    assert_eq!(cold["request"], json!({"schema": "zorn.navigation/v1", "base": base,
        "query": {"kind": "symbols", "name": "clamp"}}), "the CLI builds exactly the §8.8 request");
    assert_eq!(cold["response"]["status"], "ok");
    assert_eq!(cold["response"]["total"], 1);
    assert_eq!(cold["response"]["next_offset"], Value::Null);
    assert_eq!(cold["response"]["items"][0]["def"], json!({"kind": "function", "name": "clamp"}));
    let texts = check_matches(&cold, &source);
    assert!(texts[0].starts_with("fn clamp(value: i32) -> i32 {") && texts[0].ends_with('}'), "{texts:?}");

    // Warm: one inspect, no IR, and the same answer.
    let warm = t.ask(id, &["symbols", "clamp"]);
    assert_eq!(warm["index"]["outcome"], "loaded", "{warm}");
    assert_eq!(methods(&warm), ["inspect"]);
    assert_eq!(warm["response"], cold["response"]);
    assert_eq!(warm["matches"], cold["matches"]);
    let received = warm["transfer"]["received_bytes"].as_u64().unwrap() as usize;
    assert!(received * 3 < ir_len, "a warm query receives {received} bytes, the IR is {ir_len}");
    assert_eq!(warm["transfer"]["index_bytes_read"].as_u64(), Some(std::fs::metadata(&zornnav).unwrap().len()), "{warm}");
    assert_eq!(warm["transfer"]["source_bytes_read"].as_u64(), Some(source.len() as u64), "{warm}");

    // Symbols: qualified and leaf spellings, kinds, negatives.
    let hp = t.ask(id, &["symbols", "hp"]);
    assert_eq!(hp["response"]["status"], "ambiguous");
    assert_eq!(item_names(&hp, "def"), ["Player.hp", "Enemy.hp"]);
    assert_eq!(check_matches(&hp, &source), ["hp: u8", "hp: u8"]);
    let qualified = t.ask(id, &["symbols", "Enemy.hp", "--def-kind", "field"]);
    assert_eq!(qualified["request"]["query"], json!({"kind": "symbols", "name": "Enemy.hp", "def_kind": "field"}));
    assert_eq!((qualified["response"]["status"].as_str(), qualified["response"]["total"].as_u64()), (Some("ok"), Some(1)));
    assert_eq!(qualified["matches"][0]["reason"], "qualified_name");
    check_matches(&qualified, &source);
    let step = t.ask(id, &["symbols", "world.step"]);
    assert_eq!(step["response"]["items"][0]["def"], json!({"kind": "function", "name": "world.step"}));
    let (line, _) = position(&source, source.find("fn world.step").unwrap());
    assert_eq!(step["matches"][0]["canonical"]["line"].as_u64(), Some(line));
    assert_eq!(step["matches"][0]["canonical"]["column"], 1);
    check_matches(&step, &source);
    let world = t.ask(id, &["symbols", "world"]);
    assert_eq!(world["response"]["items"][0]["def"], json!({"kind": "cell", "name": "world"}));
    let wrong_kind = t.ask(id, &["symbols", "hp", "--def-kind", "function"]);
    assert_eq!(wrong_kind["response"], json!({"base": base, "status": "no_match", "total": 0, "items": [], "next_offset": null}));
    assert_eq!(wrong_kind["matches"], json!([]));
    let missing = t.ask(id, &["symbols", "nowhere"]);
    assert_eq!(missing["response"]["status"], "no_match");

    // Calls in both directions; call sites are canonical text.
    let callers = t.ask(id, &["calls", "clamp", "--incoming"]);
    assert_eq!(callers["request"]["query"], json!({"kind": "calls", "def": {"kind": "function", "name": "clamp"}, "direction": "incoming"}));
    assert_eq!(item_names(&callers, "caller"), ["nudge", "world.step"]);
    assert_eq!(check_matches(&callers, &source), ["clamp(pos.x + dx)", "clamp(w.enemy.pos.y)"]);
    assert!(callers["matches"].as_array().unwrap().iter().all(|m| m["reason"] == "direct_call" && m["location"].is_null()));
    let callees = t.ask(id, &["calls", "world.step", "--outgoing"]);
    assert_eq!(item_names(&callees, "callee"), ["nudge", "nudge", "heal", "heal", "clamp"]);
    assert_eq!(check_matches(&callees, &source), ["nudge(inout w.player.pos, 1)", "nudge(inout w.enemy.pos, -1)",
        "heal(inout w.player.hp)", "heal(inout w.enemy.hp)", "clamp(w.enemy.pos.y)"]);
    let none = t.ask(id, &["calls", "world.step", "--incoming"]);
    assert_eq!(none["response"]["status"], "no_match");
    let absent = t.ask(id, &["calls", "nowhere", "--outgoing"]);
    assert_eq!(absent["response"]["status"], "no_match");

    // Accesses: direct and possible, reads and writes.
    let writes = t.ask(id, &["accesses", "World.ticks", "--write"]);
    assert_eq!(writes["request"]["query"], json!({"kind": "accesses", "def": {"kind": "field", "name": "World.ticks"}, "mode": "write"}));
    assert_eq!(check_matches(&writes, &source), ["w.ticks"]);
    assert_eq!(writes["matches"][0]["reason"], "direct_write");
    let pos_writes = t.ask(id, &["accesses", "Player.pos", "--write"]);
    assert_eq!(check_matches(&pos_writes, &source), ["w.player.pos"]);
    assert_eq!(pos_writes["matches"][0]["reason"], "possible_write");
    let y_reads = t.ask(id, &["accesses", "Vec2.y", "--read"]);
    assert_eq!(check_matches(&y_reads, &source), ["w.enemy.pos.y"]);
    assert_eq!(y_reads["matches"][0]["reason"], "direct_read");
    let enemy_reads = t.ask(id, &["accesses", "World.enemy", "--read"]);
    assert_eq!(enemy_reads["response"]["total"], 3);
    check_matches(&enemy_reads, &source);
    let not_field = t.ask(id, &["accesses", "clamp", "--read"]);
    assert_eq!(not_field["response"]["status"], "no_match", "a missing field definition is no_match");

    // Snippets: the whole declaration on one page, or byte pages that reassemble it.
    let heal = t.ask(id, &["snippet", "function", "heal"]);
    assert_eq!(heal["request"]["query"], json!({"kind": "snippet", "def": {"kind": "function", "name": "heal"}}));
    assert_eq!(heal["response"]["status"], "ok");
    assert_eq!(heal["response"]["text"], "fn heal(inout hp: u8) -> void {\n    hp += 1u8;\n}");
    assert_eq!(heal["response"]["next_offset"], Value::Null);
    assert_eq!(text(&source, &heal["response"]["span"]), heal["response"]["text"].as_str().unwrap());
    assert_eq!(check_matches(&heal, &source), [heal["response"]["text"].as_str().unwrap()]);
    assert_eq!(heal["matches"][0]["canonical"]["span"], heal["response"]["span"]);
    let field = t.ask(id, &["snippet", "field", "World.ticks"]);
    assert_eq!(field["response"]["text"], "ticks: u64");
    let vec2 = t.ask(id, &["snippet", "type", "Vec2"]);
    assert_eq!(vec2["response"]["text"], "struct Vec2 {\n    x: i32,\n    y: i32,\n}");
    let no_snippet = t.ask(id, &["snippet", "function", "nowhere"]);
    assert_eq!(no_snippet["response"], json!({"base": base, "status": "no_match", "span": null, "text": "", "next_offset": null}));
    assert_eq!(no_snippet["matches"], json!([]));
    let whole = t.ask(id, &["snippet", "function", "world.init"]);
    let declaration = whole["response"]["text"].as_str().unwrap().to_string();
    let (mut offset, mut joined, mut pages) = (0u64, String::new(), 0);
    loop {
        let offset_text = offset.to_string();
        let page = t.ask(id, &["snippet", "function", "world.init", "--limit", "16", "--offset", &offset_text, "--base", &s(&base)]);
        assert_eq!(page["request"]["limit"], 16);
        assert_eq!(page["matches"][0]["canonical"]["span"], whole["response"]["span"], "a snippet match describes the declaration");
        assert_eq!(text(&source, &page["response"]["span"]), page["response"]["text"].as_str().unwrap());
        joined.push_str(page["response"]["text"].as_str().unwrap());
        pages += 1;
        match page["response"]["next_offset"].as_u64() {
            Some(next) => offset = next,
            None => break,
        }
    }
    assert_eq!(joined, declaration);
    assert!(pages > 4, "{pages} pages");

    // Paging a list with --limit and continuing with --offset under the returned base.
    let first = t.ask(id, &["symbols", "hp", "--limit", "1"]);
    assert_eq!((first["response"]["total"].as_u64(), first["response"]["next_offset"].as_u64()), (Some(2), Some(1)));
    assert_eq!(item_names(&first, "def"), ["Player.hp"]);
    let next = first["response"]["next_offset"].to_string();
    let second = t.ask(id, &["symbols", "hp", "--limit", "1", "--offset", &next, "--base", &s(&first["response"]["base"])]);
    assert_eq!(second["request"], json!({"schema": "zorn.navigation/v1", "base": base,
        "query": {"kind": "symbols", "name": "hp"}, "offset": 1, "limit": 1}));
    assert_eq!(item_names(&second, "def"), ["Enemy.hp"]);
    assert_eq!(second["response"]["status"], "ambiguous", "status is computed before paging");
    assert_eq!(second["response"]["next_offset"], Value::Null);
    let mut paged = Vec::new();
    let mut offset = Some(0u64);
    while let Some(at) = offset {
        let at = at.to_string();
        let page = t.ask(id, &["calls", "world.step", "--outgoing", "--limit", "2", "--offset", &at, "--ir-hash", V1_HASH]);
        assert_eq!(page["response"]["total"], 5);
        paged.extend(page["response"]["items"].as_array().unwrap().iter().cloned());
        offset = page["response"]["next_offset"].as_u64();
    }
    assert_eq!(json!(paged), callees["response"]["items"]);

    // A complete request answers identically and is echoed exactly.
    let request = json!({"schema": "zorn.navigation/v1", "base": base,
        "query": {"kind": "calls", "def": {"kind": "function", "name": "clamp"}, "direction": "incoming"}});
    let direct = t.ask(id, &["--request", &s(&request)]);
    assert_eq!(direct["request"], request);
    assert_eq!(direct["response"], callers["response"]);
    assert_eq!(direct["matches"], callers["matches"]);

    // Context of a function, a field, an ambiguous leaf and a missing name.
    let nudge = t.ask(id, &["context", "nudge"]);
    assert_eq!(nudge["request"]["query"], json!({"kind": "symbols", "name": "nudge"}));
    let context = &nudge["context"];
    assert_eq!(context["def"], json!({"kind": "function", "name": "nudge"}));
    let pages = context["pages"].as_object().unwrap();
    let mut keys: Vec<_> = pages.keys().cloned().collect();
    keys.sort();
    assert_eq!(keys, ["callees", "callers", "snippet"]);
    for page in pages.values() {
        assert_eq!(page.as_object().unwrap().len(), 3, "{page}");
        assert_eq!(page["request"]["base"], base);
        assert_eq!(page["response"]["base"], base);
        check_matches(page, &source);
    }
    assert_eq!(pages["snippet"]["request"]["query"], json!({"kind": "snippet", "def": {"kind": "function", "name": "nudge"}}));
    assert_eq!(pages["snippet"]["response"]["text"], "fn nudge(inout pos: Vec2, dx: i32) -> void {\n    pos.x = clamp(pos.x + dx);\n}");
    assert_eq!(pages["callers"]["request"]["query"]["direction"], "incoming");
    assert_eq!(item_names(&pages["callers"], "caller"), ["world.step", "world.step"]);
    assert_eq!(pages["callees"]["request"]["query"]["direction"], "outgoing");
    assert_eq!(item_names(&pages["callees"], "callee"), ["clamp"]);
    let ticks = t.ask(id, &["context", "World.ticks"]);
    let pages = ticks["context"]["pages"].as_object().unwrap();
    let mut keys: Vec<_> = pages.keys().cloned().collect();
    keys.sort();
    assert_eq!(keys, ["reads", "snippet", "writes"]);
    assert_eq!(pages["snippet"]["response"]["text"], "ticks: u64");
    assert_eq!(pages["reads"]["request"]["query"]["mode"], "read");
    assert_eq!(check_matches(&pages["reads"], &source), ["w.ticks"]);
    assert_eq!(check_matches(&pages["writes"], &source), ["w.ticks"]);
    let ambiguous = t.ask(id, &["context", "hp"]);
    assert_eq!(ambiguous["response"]["status"], "ambiguous");
    assert_eq!(ambiguous["context"], Value::Null);
    let fields = t.ask(id, &["context", "hp", "--def-kind", "field"]);
    assert_eq!(fields["context"], Value::Null, "two fields named hp stay ambiguous");
    let player = t.ask(id, &["context", "Player.hp"]);
    assert_eq!(player["context"]["def"], json!({"kind": "field", "name": "Player.hp"}));
    assert_eq!(check_matches(&player["context"]["pages"]["writes"], &source), ["w.player.hp"]);
    let nothing = t.ask(id, &["context", "nowhere"]);
    assert_eq!(nothing["response"]["status"], "no_match");
    assert_eq!(nothing["context"], Value::Null);

    // Refusals. A pin that differs from the observed base is stale (exit 4).
    let wrong = "0".repeat(64);
    let v = t.refused(id, &["symbols", "clamp", "--ir-hash", &wrong], 4, "E_NAVIGATION_STALE_BASE");
    assert_eq!(v["error"]["details"]["actual"], base, "{v}");
    assert_eq!(v["error"]["details"]["expected"]["ir_hash"], json!(wrong), "{v}");
    for (member, value) in [("generation", json!(2)), ("target", json!(format!("t{}", "0".repeat(32)))), ("ir_hash", json!(wrong)),
        ("commit_id", json!(1))] {
        let mut changed = base.clone();
        changed[member] = value;
        let v = t.refused(id, &["symbols", "clamp", "--base", &s(&changed)], 4, "E_NAVIGATION_STALE_BASE");
        assert_eq!(v["error"]["details"], json!({"expected": changed, "actual": base}), "{member}: {v}");
        let mut stale = request.clone();
        stale["base"] = changed.clone();
        let v = t.refused(id, &["--request", &s(&stale)], 4, "E_NAVIGATION_STALE_BASE");
        assert_eq!(v["error"]["details"], json!({"expected": changed, "actual": base}), "{member}: {v}");
    }
    // Malformed requests (exit 2).
    let mut field_calls = request.clone();
    field_calls["query"]["def"] = json!({"kind": "field", "name": "World.ticks"});
    t.refused(id, &["--request", &s(&field_calls)], 2, "E_BAD_REQUEST");
    let mut function_accesses = request.clone();
    function_accesses["query"] = json!({"kind": "accesses", "def": {"kind": "function", "name": "clamp"}, "mode": "read"});
    t.refused(id, &["--request", &s(&function_accesses)], 2, "E_BAD_REQUEST");
    let mut unknown = request.clone();
    unknown["extra"] = json!(1);
    t.refused(id, &["--request", &s(&unknown)], 2, "E_BAD_REQUEST");
    let mut unknown_query = request.clone();
    unknown_query["query"]["extra"] = json!(true);
    t.refused(id, &["--request", &s(&unknown_query)], 2, "E_BAD_REQUEST");
    let mut schema = request.clone();
    schema["schema"] = json!("zorn.navigation/v2");
    t.refused(id, &["--request", &s(&schema)], 2, "E_BAD_REQUEST");
    t.refused(id, &["--request", "{\"schema\":"], 2, "E_BAD_REQUEST");
    for limit in ["0", "65"] {
        t.refused(id, &["symbols", "hp", "--limit", limit], 2, "E_BAD_REQUEST");
    }
    t.refused(id, &["snippet", "function", "heal", "--limit", "3"], 2, "E_BAD_REQUEST");
    // Visual queries are not served by this view (exit 4).
    let mut visible = request.clone();
    visible["query"] = json!({"kind": "visible_objects", "frame": {"window": "w1", "present": 1}});
    t.refused(id, &["--request", &s(&visible)], 4, "E_NAVIGATION_DENIED");
    let mut owners = request.clone();
    owners["query"] = json!({"kind": "property_owners", "frame": {"window": "w1", "present": 1}, "at": {"x": 0, "y": 0}, "role": "fill_color"});
    t.refused(id, &["--request", &s(&owners)], 4, "E_NAVIGATION_DENIED");
    // Usage errors (exit 2): a request carries its own base and page; pins exclude each other.
    let (request_s, base_s) = (s(&request), s(&base));
    for extra in [&["--limit", "1"][..], &["--offset", "1"], &["--ir-hash", V1_HASH], &["--base", &base_s]] {
        let mut args = vec!["--request", request_s.as_str()];
        args.extend_from_slice(extra);
        t.refused(id, &args, 2, "E_USAGE");
    }
    t.refused(id, &["symbols", "hp", "--base", &base_s, "--ir-hash", V1_HASH], 2, "E_USAGE");
    t.refused(id, &["calls", "clamp"], 2, "E_USAGE");
    t.refused(id, &["calls", "clamp", "--incoming", "--outgoing"], 2, "E_USAGE");
    t.refused(id, &["accesses", "World.ticks"], 2, "E_USAGE");
    t.refused(id, &["frobnicate", "x"], 2, "E_USAGE");
    // An unknown target.
    t.refused("no-such-cell", &["symbols", "hp"], 3, "E_TARGET_NOT_FOUND");

    // The same host process keeps the same target; the queries changed nothing.
    let again = t.ask(id, &["symbols", "hp"]);
    assert_eq!(again["response"]["base"]["target"], json!(target));
    assert_eq!(again["index"]["outcome"], "loaded");
    assert_eq!(snapshot(&t, id), before, "queries change no state, history, generation or tick");
    assert!(!t.xdg().exists(), "--index-dir keeps the default store untouched");
    t.json(&["stop", id], 0);
    t.assert_clean();
}

/// Two live revisions: stale bases after `apply`, an incremental update, rollback to a published
/// index, and recovery from corrupt or swapped store files.
#[test]
fn revisions_update_rollback_and_recovery() {
    let t = Tmp::new("revisions");
    let Some(started) = start(&t, "v1.zorn", &["--paused"]) else { return skip_note() };
    let id = started["id"].as_str().unwrap().to_string();
    let id = id.as_str();
    let v1_source = canonical_source(&t, id);
    let first = t.ask(id, &["calls", "clamp", "--incoming"]);
    assert_eq!(first["index"]["outcome"], "built");
    let old_base = first["response"]["base"].clone();
    let v1_zornnav = std::fs::read(t.store().join(format!("{V1_HASH}.zornnav"))).unwrap();

    // Apply the code-only revision 2.
    let v2 = live_str("v2.zorn");
    let applied = t.json(&["apply", id, &v2, "--base", V1_HASH], 0);
    assert_eq!(applied["result"]["ir_hash"], V2_HASH, "{applied}");
    assert_eq!(applied["result"]["migrated"], false);
    let v2_source = canonical_source(&t, id);
    assert_eq!(v2_source.as_bytes(), std::fs::read(live("v2.zorn")).unwrap());

    // The old base is stale in every form.
    let current = t.json(&["inspect", id, "--brief"], 0)["result"].clone();
    let v = t.refused(id, &["calls", "clamp", "--incoming", "--base", &s(&old_base)], 4, "E_NAVIGATION_STALE_BASE");
    assert_eq!(v["error"]["details"]["expected"], old_base);
    let actual = v["error"]["details"]["actual"].clone();
    assert_eq!((actual["ir_hash"].as_str(), &actual["generation"]), (Some(V2_HASH), &current["generation"]), "{v}");
    assert_eq!(actual["target"], old_base["target"], "the same host process");
    t.refused(id, &["calls", "clamp", "--incoming", "--ir-hash", V1_HASH], 4, "E_NAVIGATION_STALE_BASE");
    let v = t.refused(id, &["--request", &s(&first["request"])], 4, "E_NAVIGATION_STALE_BASE");
    assert_eq!(v["error"]["details"], json!({"expected": old_base, "actual": actual}));
    t.refused(id, &["symbols", "hp", "--limit", "1", "--offset", "1", "--base", &s(&old_base)], 4, "E_NAVIGATION_STALE_BASE");

    // The new revision: an incremental update from the v1 index.
    let updated = t.ask(id, &["calls", "clamp", "--incoming"]);
    let index = &updated["index"];
    assert_eq!(index["outcome"], "updated", "{updated}");
    assert_eq!(index["ir_hash"], V2_HASH);
    assert_eq!(index["previous"], V1_HASH);
    assert_eq!(index["published"], true);
    assert!(methods(&updated).contains(&"source".to_string()));
    let mut recomputed: Vec<String> = index["recomputed"].as_array().unwrap().iter().map(|d| d["name"].as_str().unwrap().to_string()).collect();
    recomputed.sort();
    assert_eq!(recomputed, ["heal", "retreat", "world.step"], "only the changed and added declarations are recomputed");
    assert_eq!(updated["response"]["base"], actual);
    assert_eq!(item_names(&updated, "caller"), ["nudge", "world.step", "retreat"]);
    assert_eq!(check_matches(&updated, &v2_source), ["clamp(pos.x + dx)", "clamp(w.enemy.pos.y)", "clamp(pos.y - 1)"]);
    let retreat = t.ask(id, &["symbols", "retreat"]);
    assert_eq!(retreat["index"]["outcome"], "loaded");
    assert_eq!(retreat["response"]["items"][0]["def"], json!({"kind": "function", "name": "retreat"}));
    assert_eq!(check_matches(&retreat, &v2_source), ["fn retreat(inout pos: Vec2) -> void {\n    pos.y = clamp(pos.y - 1);\n}"]);
    let heal = t.ask(id, &["snippet", "function", "heal"]);
    assert_eq!(heal["response"]["text"], "fn heal(inout hp: u8) -> void {\n    hp += 2u8;\n}");
    let callers = t.ask(id, &["calls", "retreat", "--incoming"]);
    assert_eq!(check_matches(&callers, &v2_source), ["retreat(inout w.enemy.pos)"]);
    let files = index_files(&t.store());
    for hash in [V1_HASH, V2_HASH] {
        assert!(files.contains(&format!("{hash}.zornnav")) && files.contains(&format!("{hash}.zorn")), "{files:?}");
    }
    assert_eq!(files.len(), 4, "{files:?}");
    assert_eq!(std::fs::read(t.store().join(format!("{V2_HASH}.zorn"))).unwrap(), v2_source.as_bytes());
    let v2_zornnav = std::fs::read(t.store().join(format!("{V2_HASH}.zornnav"))).unwrap();
    assert_eq!(std::fs::read(t.store().join(format!("{V1_HASH}.zornnav"))).unwrap(), v1_zornnav, "the v1 index is kept");

    // Rollback: the v1 index is served again with one inspect.
    t.json(&["rollback", id], 0);
    let back = t.ask(id, &["calls", "clamp", "--incoming"]);
    assert_eq!(back["index"]["outcome"], "loaded", "{back}");
    assert_eq!(back["index"]["ir_hash"], V1_HASH);
    assert_eq!(methods(&back), ["inspect"]);
    assert_eq!(back["response"]["items"], first["response"]["items"]);
    assert_eq!(back["matches"], first["matches"]);
    assert_ne!(back["response"]["base"], old_base, "rollback publishes a new generation");
    assert_eq!(canonical_source(&t, id), v1_source);
    let v = t.refused(id, &["symbols", "retreat", "--ir-hash", V2_HASH], 4, "E_NAVIGATION_STALE_BASE");
    assert_eq!(v["error"]["details"]["actual"], back["response"]["base"]);
    assert_eq!(t.ask(id, &["symbols", "retreat"])["response"]["status"], "no_match");

    // Recovery: a flipped byte, the other revision's index, and a damaged canonical source are
    // each rejected, repaired from one source request, answered correctly and republished.
    let zornnav = t.store().join(format!("{V1_HASH}.zornnav"));
    let zorn = t.store().join(format!("{V1_HASH}.zorn"));
    let mut flipped = v1_zornnav.clone();
    let at = flipped.len() - 2;
    flipped[at] ^= 1;
    let mut short = v1_source.clone().into_bytes();
    short.truncate(short.len() / 2);
    let cases: Vec<(&str, &Path, Vec<u8>)> = vec![
        ("flipped byte", &zornnav, flipped),
        ("other revision", &zornnav, v2_zornnav.clone()),
        ("truncated index", &zornnav, v1_zornnav[..v1_zornnav.len() / 2].to_vec()),
        ("damaged source", &zorn, short),
        ("removed source", &zorn, Vec::new()),
    ];
    for (case, path, bytes) in cases {
        if case == "removed source" { std::fs::remove_file(path).unwrap(); } else { std::fs::write(path, &bytes).unwrap(); }
        let rebuilt = t.ask(id, &["calls", "clamp", "--incoming"]);
        // A damaged source alone leaves the index file valid against the fetched IR: it is
        // accepted (`loaded`) and only the source is republished.
        let expected: &[&str] = if case.ends_with("source") { &["loaded"] } else { &["built", "updated"] };
        assert!(expected.contains(&rebuilt["index"]["outcome"].as_str().unwrap()), "{case}: {rebuilt}");
        assert!(rebuilt["index"]["rejected"].is_string(), "{case}: {rebuilt}");
        assert_eq!(rebuilt["index"]["published"], true, "{case}");
        assert!(methods(&rebuilt).contains(&"source".to_string()), "{case}: {rebuilt}");
        assert_eq!(rebuilt["response"]["items"], first["response"]["items"], "{case}");
        assert_eq!(rebuilt["matches"], first["matches"], "{case}");
        assert_eq!(std::fs::read(&zornnav).unwrap(), v1_zornnav, "{case}: the republished index equals the original");
        assert_eq!(std::fs::read(&zorn).unwrap(), v1_source.as_bytes(), "{case}: the canonical source is republished");
        let warm = t.ask(id, &["calls", "clamp", "--incoming"]);
        assert_eq!(warm["index"]["outcome"], "loaded", "{case}");
        assert_eq!(methods(&warm), ["inspect"], "{case}");
    }
    assert_eq!(index_files(&t.store()).len(), 4, "no temporary files remain");
    t.json(&["stop", id], 0);
    t.assert_clean();
}

/// Workspace locations for one live program in two authoring layouts, a stale and an invalid
/// workspace; a workspace never changes the response or the envelope's diagnostics.
#[test]
fn workspace_locations_for_two_layouts() {
    let t = Tmp::new("workspace");
    let Some(started) = start(&t, "v1.zorn", &["--paused"]) else { return skip_note() };
    let id = started["id"].as_str().unwrap().to_string();
    let id = id.as_str();
    let source = canonical_source(&t, id);
    let single = live_str("v1.zorn");
    let project = live_str("layout/world.zornproj");
    let v2 = live_str("v2.zorn");
    let broken = live_str("broken.zorn");
    let missing = t.path("missing.zorn").to_str().unwrap().to_string();

    // Each query and the distinct files of the split layout its locations name, in match order.
    let queries: Vec<(Vec<&str>, Vec<&str>)> = vec![
        (vec!["symbols", "hp"], vec!["types.zorn"]),
        (vec!["symbols", "Vec2"], vec!["types.zorn"]),
        (vec!["symbols", "world"], vec!["cell.zorn"]),
        (vec!["calls", "clamp", "--incoming"], vec!["logic/helpers.zorn", "hooks.zorn"]),
        (vec!["calls", "world.step", "--outgoing"], vec!["hooks.zorn"]),
        (vec!["accesses", "World.enemy", "--read"], vec!["hooks.zorn"]),
        (vec!["accesses", "Vec2.x", "--write"], vec!["logic/helpers.zorn"]),
        (vec!["snippet", "function", "world.step"], vec!["hooks.zorn"]),
        (vec!["snippet", "field", "Enemy.hp"], vec!["types.zorn"]),
        (vec!["snippet", "type", "Vec2"], vec!["types.zorn"]),
        (vec!["snippet", "function", "nudge", "--limit", "8", "--offset", "8"], vec!["logic/helpers.zorn"]),
    ];
    for (query, expected) in &queries {
        let plain = t.ask(id, query);
        assert_eq!(plain["workspace"], Value::Null);
        assert!(plain["matches"].as_array().unwrap().iter().all(|m| m["location"].is_null()), "{plain}");
        check_matches(&plain, &source);

        let with = |workspace: &String| {
            let mut args: Vec<&str> = query.clone();
            args.extend_from_slice(&["--workspace", workspace.as_str()]);
            let r = t.ask(id, &args);
            assert_eq!(r["request"], plain["request"], "{query:?} {workspace}");
            assert_eq!(r["response"], plain["response"], "a workspace never changes the response: {query:?} {workspace}");
            r
        };

        let one = with(&single);
        assert_eq!(one["workspace"], json!({"status": "verified", "ir_hash": V1_HASH}), "{one}");
        let paths = check_locations(&one, &source, &live(""));
        assert!(paths.iter().all(|p| p == "v1.zorn"), "{paths:?}");
        for m in one["matches"].as_array().unwrap() {
            assert_eq!(m["location"]["span"], m["canonical"]["span"], "v1.zorn is the canonical rendering: {m}");
        }

        let split = with(&project);
        assert_eq!(split["workspace"], json!({"status": "verified", "ir_hash": V1_HASH}), "{split}");
        let paths = check_locations(&split, &source, &live("layout"));
        let mut distinct = paths.clone();
        distinct.dedup();
        assert_eq!(&distinct, expected, "{query:?}: {split}");

        let stale = with(&v2);
        assert_eq!(stale["workspace"], json!({"status": "stale", "ir_hash": V2_HASH}), "{stale}");
        assert!(stale["matches"].as_array().unwrap().iter().all(|m| m["location"].is_null()), "{stale}");
    }

    for (workspace, what) in [(&broken, "syntax error"), (&missing, "missing file")] {
        let mut args = vec!["symbols", "hp", "--workspace", workspace.as_str()];
        let r = t.ask(id, &args);
        let ws = &r["workspace"];
        assert_eq!(ws["status"], "invalid", "{what}: {r}");
        assert_eq!(ws["ir_hash"], Value::Null, "{what}");
        assert!(ws["error"]["code"].as_str().is_some_and(|c| c.starts_with("E_")) && ws["error"]["message"].is_string(), "{what}: {ws}");
        assert!(r["matches"].as_array().unwrap().iter().all(|m| m["location"].is_null()), "{what}");
        args.truncate(2);
        assert_eq!(r["response"], t.ask(id, &args)["response"], "{what}");
    }
    let r = t.ask(id, &["symbols", "hp", "--workspace", &broken]);
    assert_eq!(r["workspace"]["error"]["code"], "E_PARSE_UNEXPECTED_TOKEN", "{r}");
    let r = t.ask(id, &["symbols", "hp", "--workspace", &missing]);
    assert_eq!(r["workspace"]["error"]["code"], "E_IO", "{r}");

    // Context pages carry locations too.
    let r = t.ask(id, &["context", "nudge", "--workspace", &project]);
    check_locations(&r, &source, &live("layout"));
    for page in r["context"]["pages"].as_object().unwrap().values() {
        check_locations(page, &source, &live("layout"));
    }

    // After apply, v2.zorn verifies and v1.zorn is stale.
    t.json(&["apply", id, &v2, "--base", V1_HASH], 0);
    let source = canonical_source(&t, id);
    let r = t.ask(id, &["calls", "clamp", "--incoming", "--workspace", &v2]);
    assert_eq!(r["workspace"], json!({"status": "verified", "ir_hash": V2_HASH}));
    assert_eq!(check_locations(&r, &source, &live("")), ["v2.zorn", "v2.zorn", "v2.zorn"]);
    let r = t.ask(id, &["calls", "clamp", "--incoming", "--workspace", &project]);
    assert_eq!(r["workspace"], json!({"status": "stale", "ir_hash": V1_HASH}));
    assert!(r["matches"].as_array().unwrap().iter().all(|m| m["location"].is_null()));
    t.json(&["stop", id], 0);
    t.assert_clean();
}

/// The store must be a private real directory: an untrusted store still answers but is never
/// written or served; the default store follows `$XDG_CACHE_HOME`, else `$HOME/.cache`.
#[test]
fn store_trust_and_default_locations() {
    let t = Tmp::new("stores");
    let Some(started) = start(&t, "v1.zorn", &["--paused"]) else { return skip_note() };
    let id = started["id"].as_str().unwrap().to_string();
    let id = id.as_str();
    let source = canonical_source(&t, id);
    let reference = t.ask(id, &["calls", "clamp", "--incoming"]);
    let good_zornnav = std::fs::read(t.store().join(format!("{V1_HASH}.zornnav"))).unwrap();

    let untrusted = |dir: &Path, label: &str, seeded: bool| {
        let before = index_files(dir);
        let v = t.query(id, &["calls", "clamp", "--incoming", "--index-dir", dir.to_str().unwrap()], 0);
        let r = &v["result"];
        check_result_shape(r);
        assert_eq!(r["index"]["published"], false, "{label}: {r}");
        assert_ne!(r["index"]["outcome"], "loaded", "{label}: an untrusted entry is never served");
        assert!(r["index"]["rejected"].is_string(), "{label}: {r}");
        assert!(methods(r).contains(&"source".to_string()), "{label}: {r}");
        assert_eq!(r["response"], reference["response"], "{label}");
        assert_eq!(r["matches"], reference["matches"], "{label}");
        check_matches(r, &source);
        assert_eq!(index_files(dir), before, "{label}: nothing is written");
        if seeded {
            assert_eq!(std::fs::read(dir.join(format!("{V1_HASH}.zornnav"))).unwrap(), good_zornnav, "{label}: the seeded file is untouched");
        }
    };
    for (mode, label) in [(0o777, "world-writable"), (0o770, "group-writable"), (0o702, "other-writable")] {
        let dir = t.path(&format!("store-{mode:o}"));
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode)).unwrap();
        untrusted(&dir, label, false);
        // A valid index in an untrusted store is not served either.
        std::fs::write(dir.join(format!("{V1_HASH}.zornnav")), &good_zornnav).unwrap();
        std::fs::write(dir.join(format!("{V1_HASH}.zorn")), source.as_bytes()).unwrap();
        untrusted(&dir, label, true);
    }
    // A symlink to a private directory is not a real directory.
    let real = t.path("real-store");
    std::fs::create_dir(&real).unwrap();
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o700)).unwrap();
    let link = t.path("linked-store");
    symlink(&real, &link).unwrap();
    untrusted(&link, "symlink", false);
    assert_eq!(index_files(&real), Vec::<String>::new());

    // A private directory that already exists is trusted.
    let r = t.query(id, &["calls", "clamp", "--incoming", "--index-dir", real.to_str().unwrap()], 0);
    assert_eq!(r["result"]["index"]["published"], true, "{r}");
    assert_eq!(std::fs::read(real.join(format!("{V1_HASH}.zornnav"))).unwrap(), good_zornnav, "location-independent index bytes");

    // Default store: $XDG_CACHE_HOME/zorn/navigation.
    std::fs::create_dir(t.xdg()).unwrap();
    std::fs::set_permissions(t.xdg(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let xdg_store = t.xdg().join("zorn").join("navigation");
    let v = t.query(id, &["calls", "clamp", "--incoming"], 0);
    assert_eq!(v["result"]["index"]["outcome"], "built", "{v}");
    assert_eq!(v["result"]["index"]["published"], true);
    assert_eq!(index_files(&xdg_store), [format!("{V1_HASH}.zorn"), format!("{V1_HASH}.zornnav")]);
    assert_eq!(mode_of(&xdg_store), 0o700);
    let v = t.query(id, &["calls", "clamp", "--incoming"], 0);
    assert_eq!(v["result"]["index"]["outcome"], "loaded", "{v}");
    assert_eq!(methods(&v["result"]), ["inspect"]);

    // Without $XDG_CACHE_HOME: $HOME/.cache/zorn/navigation.
    let home = t.path("home");
    std::fs::create_dir_all(home.join(".cache")).unwrap();
    let home_str = home.to_str().unwrap();
    let v = t.json_with(&["query", id, "symbols", "hp"], &[("HOME", home_str)], &["XDG_CACHE_HOME"], 0);
    assert_eq!(v["result"]["index"]["published"], true, "{v}");
    let home_store = home.join(".cache").join("zorn").join("navigation");
    assert_eq!(index_files(&home_store), [format!("{V1_HASH}.zorn"), format!("{V1_HASH}.zornnav")]);
    let v = t.json_with(&["query", id, "symbols", "hp"], &[("HOME", home_str)], &["XDG_CACHE_HOME"], 0);
    assert_eq!(v["result"]["index"]["outcome"], "loaded", "{v}");
    t.json(&["stop", id], 0);
    t.assert_clean();
}

/// A running host keeps ticking while warm queries read only `inspect`; a restarted host is a new
/// target that still finds the published index.
#[test]
fn running_host_and_restart() {
    let t = Tmp::new("running");
    let Some(started) = start(&t, "ticking.zorn", &["--step-deadline-ms", "0"]) else { return skip_note() };
    let id = started["id"].as_str().unwrap().to_string();
    let cold = t.ask(&id, &["accesses", "World.ticks", "--read"]);
    let base = cold["response"]["base"].clone();
    let tick0 = t.json(&["inspect", &id, "--brief"], 0)["result"]["tick"].as_u64().unwrap();
    for i in 0..20 {
        let r = t.ask(&id, &["accesses", "World.ticks", "--read", "--base", &s(&base)]);
        assert_eq!(r["index"]["outcome"], "loaded", "query {i}: {r}");
        assert_eq!(methods(&r), ["inspect"], "query {i}");
        assert_eq!(r["response"], cold["response"], "query {i}");
    }
    let brief = t.json(&["inspect", &id, "--brief"], 0)["result"].clone();
    assert_eq!(brief["status"], "running", "last fault: {}", brief["last_fault"]);
    assert!(brief["tick"].as_u64().unwrap() > tick0, "the cell kept ticking: {tick0} -> {}", brief["tick"]);
    assert_eq!(brief["generation"], base["generation"]);
    t.json(&["stop", &id], 0);
    t.assert_clean();

    // A restart is a new host incarnation: a different target, the old base is stale, and the
    // published index of the same program is loaded.
    let Some(restarted) = start(&t, "ticking.zorn", &["--paused"]) else { return skip_note() };
    let id = restarted["id"].as_str().unwrap().to_string();
    let r = t.ask(&id, &["accesses", "World.ticks", "--read"]);
    assert_ne!(r["response"]["base"]["target"], base["target"], "a restarted host has a new target");
    assert_eq!(r["response"]["base"]["ir_hash"], base["ir_hash"]);
    assert_eq!(r["index"]["outcome"], "loaded");
    assert_eq!(methods(&r), ["inspect"]);
    assert_eq!(r["response"]["items"], cold["response"]["items"]);
    let v = t.refused(&id, &["accesses", "World.ticks", "--read", "--base", &s(&base)], 4, "E_NAVIGATION_STALE_BASE");
    assert_eq!(v["error"]["details"]["actual"], r["response"]["base"]);
    assert_eq!(t.ask(&id, &["symbols", "ticks"])["response"]["base"]["target"], r["response"]["base"]["target"], "stable per process");
    let stepped = t.json(&["tick", &id, "300"], 0);
    assert_eq!(stepped["result"]["ticks_run"], 300, "{stepped}");
    assert_eq!(t.json(&["state", &id, "--path", "ticks"], 0)["result"]["value"], 299);
    t.json(&["stop", &id], 0);
    t.assert_clean();
}
