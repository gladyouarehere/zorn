//! `zorn doc` (DESIGN.md §8.3, A111): the command contract, every catalog example run with the
//! shipped compiler and host, and the API inventories checked against independent facts (the
//! platform catalog and `stdlib/` sources on disk, the checker's reserved names).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use zorn_cli::doc::{self, Example, Expect, Role};

const BIN: &str = env!("CARGO_BIN_EXE_zorn");
/// The guide must stay one readable input (bytes of the human rendering).
const GUIDE_BUDGET: usize = 96 * 1024;

fn repo() -> PathBuf { Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").canonicalize().unwrap() }

// ---- Harness ------------------------------------------------------------------------------

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A private directory with a `rt` socket directory; cells started in it are stopped on drop.
struct Tmp {
    dir: PathBuf,
}

impl Tmp {
    fn new(tag: &str) -> Tmp {
        // Socket paths must stay below UNIX_PATH_MAX (108 bytes).
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = PathBuf::from("/tmp").join(format!("zdoc-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("rt")).unwrap();
        std::fs::set_permissions(dir.join("rt"), std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        Tmp { dir }
    }

    fn rt(&self) -> String { self.dir.join("rt").to_string_lossy().into_owned() }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        if let Ok(entries) = std::fs::read_dir(self.dir.join("rt")) {
            for socket in entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "sock")) {
                let _ = run_in(&self.dir, &["--socket-dir", &self.rt(), "stop", &socket.to_string_lossy()], Duration::from_secs(30));
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

/// Runs `zorn` in `dir` with a deadline; a hung command is killed and reported as code -9.
fn run_in(dir: &Path, args: &[&str], deadline: Duration) -> Run {
    let mut child = Command::new(BIN).args(args).current_dir(dir).env_remove("ZORN_SOCKET_DIR")
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("spawn zorn");
    let (mut out, mut err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let reader = std::thread::spawn(move || { let mut s = Vec::new(); std::io::Read::read_to_end(&mut out, &mut s).ok(); s });
    let errer = std::thread::spawn(move || { let mut s = Vec::new(); std::io::Read::read_to_end(&mut err, &mut s).ok(); s });
    let start = Instant::now();
    let code = loop {
        if let Some(status) = child.try_wait().unwrap() { break status.code().unwrap_or(-1); }
        if start.elapsed() > deadline { let _ = child.kill(); let _ = child.wait(); break -9; }
        std::thread::sleep(Duration::from_millis(5));
    };
    Run { code, stdout: String::from_utf8_lossy(&reader.join().unwrap()).into_owned(), stderr: String::from_utf8_lossy(&errer.join().unwrap()).into_owned() }
}

fn zorn(dir: &Path, args: &[&str]) -> Run { run_in(dir, args, Duration::from_secs(120)) }

fn envelope(r: &Run, command: &str) -> Value {
    let text = r.stdout.trim_end_matches('\n');
    assert!(!text.contains('\n'), "exactly one JSON line expected, got:\n{}", r.stdout);
    let v: Value = serde_json::from_str(text).unwrap_or_else(|e| panic!("not JSON ({e}): {}\nstderr: {}", r.stdout, r.stderr));
    assert_eq!(v["command"], json!(command), "{v}");
    assert!(v.get("diagnostics").is_some_and(Value::is_array), "{v}");
    v
}

/// `zorn --json doc ARGS` from an empty directory, expecting exit `code`.
fn doc_json(args: &[&str], code: i32) -> Value {
    let t = Tmp::new("json");
    let mut full = vec!["--json", "doc"];
    full.extend_from_slice(args);
    let r = zorn(&t.dir, &full);
    assert_eq!(r.code, code, "zorn {full:?}: {}\n{}", r.stdout, r.stderr);
    let v = envelope(&r, "doc");
    assert_eq!(v["ok"], json!(code == 0), "{v}");
    v
}

/// `zorn doc ARGS` in text mode from an empty directory.
fn doc_text(args: &[&str], code: i32) -> String {
    let t = Tmp::new("text");
    let mut full = vec!["doc"];
    full.extend_from_slice(args);
    let r = zorn(&t.dir, &full);
    assert_eq!(r.code, code, "zorn {full:?}: {}\n{}", r.stdout, r.stderr);
    if code == 0 { assert!(r.stderr.is_empty(), "text mode writes nothing to stderr on success: {}", r.stderr); }
    if code == 0 { r.stdout } else { r.stderr }
}

// ---- Command contract -------------------------------------------------------------------------

#[test]
fn the_guide_renders_every_topic_in_order_within_its_budget() {
    let text = doc_text(&[], 0);
    let v = doc_json(&[], 0);
    let r = &v["result"];
    assert_eq!(r["kind"], json!("guide"));
    let ids: Vec<&str> = doc::topics().map(|t| t.id).collect();
    let json_ids: Vec<&str> = r["topics"].as_array().unwrap().iter().map(|t| t["id"].as_str().unwrap()).collect();
    assert_eq!(json_ids, ids, "JSON topics follow guide order");
    let mut at = 0;
    for t in doc::topics() {
        let header = format!("## `{}`: {}", t.id, t.title);
        let pos = text[at..].find(&header).unwrap_or_else(|| panic!("guide lacks {header} after byte {at}"));
        at += pos + header.len();
    }
    assert_eq!(r["size"]["bytes"], json!(text.len()), "the recorded size is the human rendering's");
    assert_eq!(r["size"]["words"], json!(text.split_whitespace().count()));
    assert!(text.len() <= GUIDE_BUDGET, "the guide grew to {} bytes (budget {GUIDE_BUDGET})", text.len());
    eprintln!("guide: {} bytes, {} words, {} topics", text.len(), text.split_whitespace().count(), ids.len());
    // Deterministic: the same bytes every time.
    assert_eq!(doc_text(&[], 0), text);
}

#[test]
fn a_focused_topic_shows_its_rules_examples_and_links_only() {
    let text = doc_text(&["let"], 0);
    assert!(text.starts_with("## `let`:"), "{text}");
    assert_eq!(text.matches("\n## `").count() + 1, 1, "one topic only");
    let v = doc_json(&["let"], 0);
    let t = &v["result"]["topic"];
    assert_eq!(v["result"]["kind"], json!("topic"));
    assert_eq!(v["result"]["matched"], json!({"by": "id", "id": "let"}));
    assert_eq!(t["command"], json!("zorn doc let"));
    for rule in t["rules"].as_array().unwrap() { assert!(text.contains(rule.as_str().unwrap()), "rule missing from text: {rule}"); }
    for e in t["examples"].as_array().unwrap() {
        assert!(text.contains(e["id"].as_str().unwrap()));
        for f in e["files"].as_array().unwrap() { assert!(text.contains(f["text"].as_str().unwrap()), "file text missing"); }
    }
}

#[test]
fn common_terms_resolve_to_their_topics() {
    for (word, topic, by) in [
        ("variable", "let", "alias"), ("loop", "for", "alias"), ("borrow", "inout", "alias"), ("ffi", "native", "alias"),
        ("callback", "callback", "id"), ("pointer", "pointer", "id"), ("cell", "cell", "id"), ("patch", "patch", "id"),
        ("native", "native", "id"), ("project", "project", "id"), ("if", "if", "id"), ("inout", "inout", "id"),
        ("E_HOOK_SIG", "cell", "code"), ("e_arg_mode_mismatch", "inout", "code"), ("LOOP", "for", "alias"),
    ] {
        let v = doc_json(&[word], 0);
        assert_eq!(v["result"]["kind"], json!("topic"), "{word}: {v}");
        assert_eq!(v["result"]["matched"], json!({"by": by, "id": topic}), "{word}");
    }
    // Several words: the first that resolves wins.
    let v = doc_json(&["for", "loop"], 0);
    assert_eq!(v["result"]["topic"]["id"], json!("for"));
}

#[test]
fn every_topic_is_reachable_and_its_text_matches_its_json() {
    for t in doc::topics() {
        let v = doc_json(&[t.id], 0);
        let text = doc_text(&[t.id], 0);
        let topic = &v["result"]["topic"];
        assert_eq!(topic["id"], json!(t.id));
        assert!(text.contains(t.title) && text.contains(t.summary), "{}", t.id);
        for rule in t.rules { assert!(text.contains(rule), "{}: rule not rendered: {rule}", t.id); }
        for e in t.examples {
            assert!(text.contains(&format!("`{}` ({})", e.id, e.kind.label())), "{}: example {} is not labelled", t.id, e.id);
            for f in e.files { assert!(text.contains(f.text), "{}: {} not rendered", t.id, f.name); }
        }
        let json_rules: Vec<&str> = topic["rules"].as_array().unwrap().iter().map(|r| r.as_str().unwrap()).collect();
        assert_eq!(json_rules, t.rules, "{}", t.id);
        for see in t.see { assert!(text.contains(&format!("`zorn doc {see}`")), "{}: see {see}", t.id); }
    }
}

#[test]
fn topics_list_in_guide_order() {
    let v = doc_json(&["topics"], 0);
    let ids: Vec<&str> = v["result"]["topics"].as_array().unwrap().iter().map(|t| t["id"].as_str().unwrap()).collect();
    assert_eq!(ids, doc::topics().map(|t| t.id).collect::<Vec<_>>());
    let text = doc_text(&["topics"], 0);
    for t in doc::topics() { assert!(text.contains(t.id) && text.contains(t.title)); }
}

#[test]
fn types_are_grouped_rows_with_ownership_and_restrictions() {
    let v = doc_json(&["types"], 0);
    let r = &v["result"];
    assert_eq!(r["kind"], json!("types"));
    let groups: Vec<&str> = r["groups"].as_array().unwrap().iter().map(|g| g["group"].as_str().unwrap()).collect();
    assert_eq!(&groups[..6], ["integer", "float", "bool", "text", "container", "declared"]);
    let rows: Vec<&Value> = r["groups"].as_array().unwrap().iter().flat_map(|g| g["entries"].as_array().unwrap()).collect();
    let row = |s: &str| *rows.iter().find(|r| r["spelling"] == json!(s)).unwrap_or_else(|| panic!("no type row {s}"));
    for p in zorn_syntax::Primitive::ALL { row(p.spelling()); }
    assert_eq!(row("i8")["range"], json!("-128 to 127"));
    assert_eq!(row("u16")["size"], json!(2));
    assert_eq!(row("String")["ownership"], json!("owned"));
    assert_eq!(row("str")["ownership"], json!("literal"));
    assert_eq!(row("Arena<T>")["size"], json!(40));
    for spelling in ["Seq<T>", "Arena<T>", "Handle<T>", "Option<T>", "[T; N]", "Bytes"] {
        assert!(!row(spelling)["restrictions"].as_array().unwrap().is_empty(), "{spelling}");
    }
    let text = doc_text(&["types"], 0);
    for r in &rows { assert!(text.contains(r["spelling"].as_str().unwrap()), "{}", r["spelling"]); }
    // A filter: exact spelling first.
    let v = doc_json(&["types", "u8"], 0);
    assert_eq!(v["result"]["groups"][0]["entries"][0]["spelling"], json!("u8"));
    let v = doc_json(&["types", "Seq"], 0);
    assert_eq!(v["result"]["groups"][0]["entries"][0]["spelling"], json!("Seq<T>"));
}

fn entries(v: &Value) -> Vec<&Value> { v["result"]["entries"].as_array().unwrap().iter().collect() }

#[test]
fn functions_list_builtins_stdlib_and_platform_imports_with_exact_names_first() {
    let v = doc_json(&["functions"], 0);
    let all = entries(&v);
    let origins: BTreeSet<&str> = all.iter().map(|e| e["origin"].as_str().unwrap()).collect();
    assert_eq!(origins, BTreeSet::from(["builtin", "platform", "stdlib"]));
    let text = doc_text(&["functions"], 0);
    for e in &all {
        for f in e["forms"].as_array().unwrap() { assert!(text.contains(f["signature"].as_str().unwrap()), "{}", f["signature"]); }
    }
    // Exact names sort first, whatever their origin.
    for name in ["seq_get", "println", "textmap::insert", "zorn_files_read", "arena_free"] {
        let v = doc_json(&["functions", name], 0);
        assert_eq!(entries(&v)[0]["name"], json!(name), "{name}");
    }
    // A generic family keeps its placeholders; an overloaded one lists every form.
    let v = doc_json(&["functions", "println"], 0);
    let println = entries(&v)[0];
    assert_eq!(println["forms"].as_array().unwrap().len(), 2);
    assert_eq!(println["caps"], json!(["stdout"]));
    assert_eq!(println["forms"][1]["params"][0], json!({"name": "t", "mode": "in", "type": "String"}));
    let v = doc_json(&["functions", "seq_push"], 0);
    assert_eq!(entries(&v)[0]["forms"][0]["signature"], json!("seq_push(inout s: Seq<T>, v: T) -> void"));
    // Specialized libraries are shown with their own element types.
    let v = doc_json(&["functions", "insert"], 0);
    let sig = |name: &str| entries(&v).iter().find(|e| e["name"] == json!(name)).map(|e| e["forms"][0]["signature"].clone());
    assert_eq!(sig("textmap::insert"), Some(json!("textmap::insert(inout map: textmap::Map, move entry: textmap::Entry) -> bool")));
    assert_eq!(sig("textvalues::insert"), Some(json!("textvalues::insert(inout map: textvalues::Map, move entry: textvalues::Entry) -> bool")));
    let lib = entries(&v).into_iter().find(|e| e["name"] == json!("textmap::insert")).unwrap();
    assert_eq!(lib["library"], json!("textmap"));
    assert_eq!(lib["manifest"], json!("textmap/counts.zornproj"));
    // Platform imports carry the declaration to write and their restrictions.
    let v = doc_json(&["functions", "zorn_stdin_read"], 0);
    let e = entries(&v)[0];
    assert_eq!(e["declaration"], json!("extern \"C\" fn zorn_stdin_read(inout p0: Bytes, p1: usize, p2: usize) caps [stdin] -> i64;"));
    assert!(e["restrictions"].as_array().unwrap().iter().any(|r| r.as_str().unwrap().contains("E_EXTERN_RUN_ONCE")));
    // Partial filters, by prefix, library or capability.
    let v = doc_json(&["functions", "string_"], 0);
    assert!(entries(&v).iter().all(|e| e["name"].as_str().unwrap().contains("string_")));
    assert_eq!(entries(&v).len(), 18);
    let v = doc_json(&["functions", "textmap::"], 0);
    assert!(entries(&v).iter().all(|e| e["library"] == json!("textmap")));
    let v = doc_json(&["functions", "clock"], 0);
    assert!(entries(&v).iter().any(|e| e["name"] == json!("zorn_clock_now_ns")));
}

#[test]
fn a_function_name_or_partial_name_is_a_lookup_word() {
    let v = doc_json(&["seq_push"], 0);
    assert_eq!(v["result"]["kind"], json!("functions"));
    assert_eq!(v["result"]["matched"]["by"], json!("name"));
    assert_eq!(entries(&v).len(), 1);
    let v = doc_json(&["string_push"], 0);
    assert_eq!(v["result"]["matched"]["by"], json!("partial"));
    assert!(entries(&v).len() >= 3);
    let v = doc_json(&["i64"], 0);
    assert!(matches!(v["result"]["kind"].as_str(), Some("topic" | "types")), "{v}");
}

#[test]
fn examples_are_labelled_and_reuse_the_guide_snippets() {
    let v = doc_json(&["examples"], 0);
    let all: Vec<&Value> = v["result"]["examples"].as_array().unwrap().iter().collect();
    assert_eq!(all.len(), doc::examples().count());
    let labels: BTreeSet<&str> = all.iter().map(|e| e["label"].as_str().unwrap()).collect();
    assert_eq!(labels, BTreeSet::from(["cell", "ordinary program", "patch", "trusted binding"]));
    let guide = doc_text(&[], 0);
    for e in &all {
        for f in e["files"].as_array().unwrap() { assert!(guide.contains(f["text"].as_str().unwrap()), "{} is not in the guide", e["id"]); }
        assert!(!e["commands"].as_array().unwrap().is_empty());
    }
    let v = doc_json(&["examples", "for"], 0);
    assert_eq!(v["result"]["topic"], json!("for"));
    assert!(v["result"]["examples"].as_array().unwrap().iter().any(|e| e["id"] == json!("for-range")));
    let v = doc_json(&["examples", "loop"], 0);
    assert_eq!(v["result"]["topic"], json!("for"), "examples accept aliases");
    let text = doc_text(&["examples", "inout"], 0);
    assert!(text.contains("bump(inout count);"), "{text}");
}

#[test]
fn misses_name_the_nearest_topics_and_a_recovery_command() {
    let v = doc_json(&["lopp"], 2);
    let e = &v["error"];
    assert_eq!(e["code"], json!("E_USAGE"));
    assert_eq!(e["details"]["reason"], json!("no_match"));
    assert_eq!(e["details"]["query"], json!("lopp"));
    assert_eq!(e["details"]["suggestions"]["topics"][0]["id"], json!("for"));
    assert!(e["details"]["commands"].as_array().unwrap().contains(&json!("zorn doc topics")));
    let v = doc_json(&["qqqqqqqq"], 2);
    assert_eq!(v["error"]["details"]["commands"], json!(["zorn doc topics"]));
    let v = doc_json(&["functions", "seq_pushh"], 2);
    assert!(v["error"]["details"]["suggestions"]["functions"].as_array().unwrap().contains(&json!("seq_push")), "{v}");
    let v = doc_json(&["types", "strin"], 0);
    assert_eq!(v["result"]["groups"][0]["entries"][0]["spelling"], json!("String"), "a prefix filter matches");
    doc_json(&["types", "qqqq"], 2);
    doc_json(&["examples", "nosuchtopic"], 2);
    let v = doc_json(&["topics", "extra"], 2);
    assert_eq!(v["error"]["details"]["reason"], json!("usage"));
    doc_json(&["a", "b", "c"], 2);
    let text = doc_text(&["lopp"], 2);
    assert!(text.contains("error[E_USAGE]") && text.contains("nearest: for"), "{text}");
}

#[test]
fn help_lists_and_explains_doc() {
    let t = Tmp::new("help");
    let r = zorn(&t.dir, &["help"]);
    assert_eq!(r.code, 0);
    assert!(r.stdout.contains("zorn doc [<topic>"), "{}", r.stdout);
    assert!(r.stdout.contains("`zorn doc` is the language guide"), "{}", r.stdout);
    let r = zorn(&t.dir, &["help", "doc"]);
    assert_eq!(r.code, 0);
    assert!(r.stdout.contains("zorn doc functions [<filter>]") && r.stdout.contains("reason no_match"), "{}", r.stdout);
    let v = envelope(&zorn(&t.dir, &["--json", "help", "doc"]), "help");
    assert!(v["result"]["details"].as_str().unwrap().contains("zorn doc examples"));
}

// ---- Diagnostic links -------------------------------------------------------------------------

#[test]
fn diagnostics_and_explanations_link_their_topic() {
    let t = Tmp::new("diag");
    std::fs::write(t.dir.join("hook.zorn"), "struct S {\n    n: i64,\n}\n\ncell c {\n    state: S;\n}\n\nfn c.init() -> S {\n    return S { n: 0 };\n}\n\nfn c.step(inout s: S) -> void {\n    s.n += 1;\n}\n").unwrap();
    std::fs::write(t.dir.join("mode.zorn"), "fn bump(inout n: i32) -> void {\n    n += 1;\n}\n\nlet mut count: i32 = 0;\nbump(count);\n").unwrap();
    for (file, code, topic) in [("hook.zorn", "E_HOOK_SIG", "cell"), ("mode.zorn", "E_ARG_MODE_MISMATCH", "inout")] {
        let r = zorn(&t.dir, &["--json", "check", file]);
        assert_eq!(r.code, 1, "{}", r.stdout);
        let v = envelope(&r, "check");
        let d = &v["diagnostics"][0];
        assert_eq!(d["code"], json!(code), "{v}");
        assert_eq!(d["doc"], json!({"topic": topic, "command": format!("zorn doc {topic}")}), "{v}");
        let r = zorn(&t.dir, &["check", file]);
        assert!(r.stderr.contains(&format!("  = doc: zorn doc {topic}\n")), "{}", r.stderr);
        let r = zorn(&t.dir, &["explain", code]);
        assert!(r.stdout.contains(&format!("doc:     zorn doc {topic}")), "{}", r.stdout);
        let v = envelope(&zorn(&t.dir, &["--json", "explain", code]), "explain");
        assert_eq!(v["result"]["entries"][0]["doc"]["topic"], json!(topic));
    }
    // A general code links nowhere.
    let v = envelope(&zorn(&t.dir, &["--json", "explain", "E_TYPE_MISMATCH"]), "explain");
    assert_eq!(v["result"]["entries"][0]["doc"], Value::Null);
}

#[test]
fn every_linked_code_is_a_registered_code() {
    let t = Tmp::new("codes");
    let v = envelope(&zorn(&t.dir, &["--json", "explain", "--list"]), "explain");
    let known: BTreeSet<&str> = v["result"]["codes"].as_array().unwrap().iter().map(|c| c["code"].as_str().unwrap()).collect();
    for topic in doc::topics() {
        for code in topic.codes { assert!(known.contains(code), "{}: {code} is not a registered code", topic.id); }
    }
}

// ---- Coverage map -------------------------------------------------------------------------------

/// What the guide must teach, the topic that teaches it, and text that topic must show. A subject
/// that loses its text, or a topic that is renamed, fails here by name.
const COVERAGE: &[(&str, &str, &[&str])] = &[
    ("literals", "scalars", &["0x", "1_000", "true"]),
    ("the four let forms", "let", &["let x = 1;", "let x: i32 = 1;", "let mut x = 1;", "let mut x: i32 = 1;"]),
    ("operators", "operators", &["%", "&&", "<<"]),
    ("casts", "cast", &["cast<T>(e)", "truncate<T>(e)"]),
    ("traps", "traps", &["TRAP_INT_OVERFLOW", "TRAP_DIV_ZERO", "assert"]),
    ("if", "if", &["else if"]),
    ("while, break, continue", "while", &["while ", "break", "continue"]),
    ("for", "for", &["for i in"]),
    ("match", "match", &["match "]),
    ("structs", "struct", &["struct "]),
    ("enums", "enum", &["enum "]),
    ("arrays", "array", &["[T; N]", "a.len"]),
    ("options", "option", &["Some(", "None"]),
    ("strings", "string", &["String", "string_push"]),
    ("bytes", "bytes", &["Bytes", "bytes_"]),
    ("collections", "seq", &["Seq<", "seq_push"]),
    ("arenas and handles", "arena", &["Arena<", "Handle<", "arena_alloc"]),
    ("value, in and inout parameters", "inout", &["fn bump(inout n: i32)", "bump(inout count)", "in "]),
    ("move", "ownership", &["move "]),
    ("modules and visibility", "module", &["pub fn", "import "]),
    ("standard library use", "map", &["share/zorn/stdlib", "import textmap"]),
    ("effects and grants", "caps", &["caps [", "--grant"]),
    ("project files", "project", &["zorn.project/v"]),
    ("run-once programs", "program", &["run-once"]),
    ("a minimal live cell", "cell", &["fn counter.init()", "fn counter.step(inout s: State, dt: f64)", "fn counter.destroy"]),
    ("a cell or a one-shot program, and what is live-editable", "cell", &["one-shot", "live-editable"]),
    ("a checked patch", "patch", &["patch counter base #", "zorn verify"]),
    ("a checked migration", "migrate", &["migrate State#"]),
    ("what to use instead of a pointer", "pointer", &["inout", "Handle", "index", "Option"]),
    ("a header-backed binding with no authored C", "native", &["header(", "native.sources"]),
    ("C strings and in str", "native", &["c_cstr", "in str"]),
    ("native records and unions", "native", &["c_zero", "union"]),
    ("native addresses", "native", &["c_addr", "c_deref"]),
    ("null and out values", "native", &["c_null"]),
    ("native cleanup", "native", &["frees"]),
    ("caps [native] and --allow-native", "native", &["caps [native]", "--allow-native"]),
    ("stable callbacks with a failure value", "callback", &["callback(", "is what C receives when dispatch fails"]),
    ("a patchable target behind a fixed adapter", "callback", &["calls switch when the patch commits", "needs a restart"]),
    ("shipping a native program", "native", &["native-adapter.so", "readelf -d", "static"]),
    ("the minimal v3 manifest", "project", &["\"libraries\":[\"SDL3\"]", "header(\"SDL3/SDL.h\");", "native.libraries"]),
];

#[test]
fn the_coverage_map_finds_every_required_subject_in_its_topic() {
    let mut missing = Vec::new();
    let mut map: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (subject, topic, needles) in COVERAGE {
        map.entry(topic).or_default().push(subject);
        let Some(t) = doc::topic(topic) else {
            missing.push(format!("{subject}: no topic `{topic}`"));
            continue;
        };
        let text = doc::render::topic_text(t, true);
        for needle in *needles {
            if !text.contains(needle) { missing.push(format!("{subject}: `zorn doc {topic}` does not show {needle:?}")); }
        }
    }
    for (topic, subjects) in &map { eprintln!("{topic}: {}", subjects.join("; ")); }
    assert!(missing.is_empty(), "the guide lost required subjects:\n{}", missing.join("\n"));
}

#[test]
fn every_keyword_is_shown_in_the_guide() {
    let code: String = doc::examples().flat_map(|(_, e)| e.files.iter().map(|f| f.text)).collect::<Vec<_>>().join("\n");
    let prose: String = doc::topics().flat_map(|t| t.rules.iter().copied()).collect::<Vec<_>>().join("\n");
    let word = |text: &str, w: &str| {
        text.match_indices(w).any(|(at, _)| {
            let before = text[..at].chars().next_back();
            let after = text[at + w.len()..].chars().next();
            !before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') && !after.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
        })
    };
    let keywords: Vec<&str> = zorn_syntax::keywords().collect();
    assert!(keywords.len() > 30 && keywords.contains(&"inout"), "{keywords:?}");
    for k in keywords {
        // A keyword appears in a checked example, or (when it is only reserved) in a rule's code.
        assert!(word(&code, k) || prose.contains(&format!("`{k}")), "no example or rule shows the keyword `{k}`");
    }
}

// ---- API coverage against independent facts ---------------------------------------------------

#[test]
fn every_platform_import_is_documented_as_declared() {
    let catalog: Value = serde_json::from_str(&std::fs::read_to_string(repo().join("runtime/platform/base.zornplatform.json")).unwrap()).unwrap();
    let v = doc_json(&["functions", "platform"], 0);
    let documented: BTreeMap<&str, &Value> = entries(&v).into_iter().filter(|e| e["origin"] == json!("platform"))
        .map(|e| (e["name"].as_str().unwrap(), e)).collect();
    let imports = catalog["imports"].as_array().unwrap();
    assert_eq!(documented.len(), imports.len(), "one entry per platform import");
    for import in imports {
        let name = import["name"].as_str().unwrap();
        let e = documented.get(name).unwrap_or_else(|| panic!("{name} is not documented"));
        let params: Vec<(&str, &str)> = e["forms"][0]["params"].as_array().unwrap().iter().map(|p| (p["mode"].as_str().unwrap(), p["type"].as_str().unwrap())).collect();
        let expected: Vec<(&str, &str)> = import["params"].as_array().unwrap().iter().map(|p| (p["mode"].as_str().unwrap(), p["type"].as_str().unwrap())).collect();
        assert_eq!(params, expected, "{name}");
        assert_eq!(e["forms"][0]["result"], import["ret"], "{name}");
        let caps: Vec<&str> = import["cap"].as_str().into_iter().collect();
        assert_eq!(e["caps"], json!(caps), "{name}");
        assert_eq!(e["summary"], import["doc"], "{name}");
    }
}

fn stdlib_files() -> BTreeSet<String> {
    fn walk(dir: &Path, root: &Path, out: &mut BTreeSet<String>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() { walk(&path, root, out); }
            else if path.extension().is_some_and(|x| x == "zorn" || x == "zornproj") {
                out.insert(path.strip_prefix(root).unwrap().to_string_lossy().into_owned());
            }
        }
    }
    let root = repo().join("stdlib");
    let mut out = BTreeSet::new();
    walk(&root, &root, &mut out);
    out
}

#[test]
fn every_public_stdlib_function_is_documented_and_nothing_else() {
    let embedded: BTreeSet<String> = doc::api::STDLIB_FILES.iter().map(|(p, _)| p.to_string()).collect();
    assert_eq!(embedded, stdlib_files(), "doc::api::STDLIB_FILES must list exactly the shipped stdlib files");
    let root = repo().join("stdlib");
    let mut expected = BTreeSet::new();
    for manifest in stdlib_files().iter().filter(|p| p.ends_with(".zornproj")) {
        let m: Value = serde_json::from_str(&std::fs::read_to_string(root.join(manifest)).unwrap()).unwrap();
        let name = m["name"].as_str().unwrap();
        let dir = Path::new(manifest).parent().unwrap();
        for source in m["sources"].as_array().unwrap() {
            let text = std::fs::read_to_string(root.join(dir).join(source.as_str().unwrap())).unwrap();
            for line in text.lines() {
                if let Some(rest) = line.strip_prefix("pub fn ") {
                    let function = rest.split('(').next().unwrap().trim();
                    expected.insert(format!("{name}::{function}"));
                }
            }
        }
    }
    let v = doc_json(&["functions", "stdlib"], 0);
    let documented: BTreeSet<String> = entries(&v).into_iter().filter(|e| e["origin"] == json!("stdlib"))
        .map(|e| e["name"].as_str().unwrap().to_string()).collect();
    assert_eq!(documented, expected);
}

#[test]
fn every_documented_builtin_is_a_reserved_name_of_the_checker() {
    let v = doc_json(&["functions", "builtin"], 0);
    let names: Vec<String> = entries(&v).into_iter().filter(|e| e["origin"] == json!("builtin")).map(|e| e["name"].as_str().unwrap().to_string()).collect();
    assert_eq!(names.len(), zorn_check::builtins::BUILTINS.len());
    let t = Tmp::new("reserved");
    for name in &names {
        let file = t.dir.join("r.zorn");
        std::fs::write(&file, format!("fn {name}() -> void {{}}\n\nprintln(\"x\");\n")).unwrap();
        let r = zorn(&t.dir, &["--json", "check", "r.zorn"]);
        let v = envelope(&r, "check");
        assert!(v["diagnostics"].as_array().unwrap().iter().any(|d| d["code"] == json!("E_RESERVED_NAME")), "{name} is documented as a built-in but not reserved: {v}");
    }
    // And a name that is not a built-in is accepted.
    std::fs::write(t.dir.join("r.zorn"), "fn not_a_builtin() -> void {}\n\nprintln(\"x\");\n").unwrap();
    let v = envelope(&zorn(&t.dir, &["--json", "check", "r.zorn"]), "check");
    assert!(!v["diagnostics"].as_array().unwrap().iter().any(|d| d["code"] == json!("E_RESERVED_NAME")), "{v}");
}

/// The `zorn doc` commands a Markdown text shows in code spans and code blocks (where a trailing
/// `# comment` is not part of the command).
fn doc_commands(markdown: &str) -> BTreeSet<String> {
    let mut commands = BTreeSet::new();
    let mut fenced = false;
    for line in markdown.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        let code: Vec<&str> = if fenced { vec![line.split(" #").next().unwrap_or(line)] } else { line.split('`').skip(1).step_by(2).collect() };
        for c in code.into_iter().map(str::trim) {
            if c == "zorn doc" || c.starts_with("zorn doc ") || c.starts_with("zorn --json doc") { commands.insert(c.to_string()); }
        }
    }
    commands
}

#[test]
fn the_skill_and_readme_doc_commands_work() {
    let skill = std::fs::read_to_string(repo().join("skill/zorn/SKILL.md")).unwrap();
    let commands = doc_commands(&skill);
    for required in ["zorn doc let", "zorn doc examples for", "zorn doc types", "zorn doc pointer", "zorn doc cell", "zorn doc project", "zorn doc native"] {
        assert!(commands.contains(required), "SKILL.md lacks `{required}`");
    }
    assert!(commands.iter().any(|c| c.starts_with("zorn doc functions ")), "SKILL.md lacks a `zorn doc functions <filter>` command");
    assert!(commands.iter().any(|c| c.contains("--json")), "SKILL.md lacks a JSON lookup");
    let readme = doc_commands(&std::fs::read_to_string(repo().join("README.md")).unwrap());
    assert!(readme.contains("zorn doc loop"), "README.md shows no `zorn doc` lookup");
    let t = Tmp::new("skill");
    for command in commands.iter().chain(&readme) {
        let words: Vec<&str> = command.split_whitespace().skip(1).collect();
        if words.iter().any(|w| w.starts_with('<')) { continue; }
        let r = zorn(&t.dir, &words);
        assert_eq!(r.code, 0, "`{command}` from SKILL.md or README.md failed: {}{}", r.stdout, r.stderr);
    }
}

// ---- Every example, run ------------------------------------------------------------------------

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() { copy_dir(&path, &to.join(entry.file_name())); } else { std::fs::copy(&path, to.join(entry.file_name())).unwrap(); }
    }
}

fn write_files(dir: &Path, e: &Example) {
    for f in e.files {
        let path = dir.join(f.name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, f.text).unwrap();
    }
    for d in e.stdlib { copy_dir(&repo().join("stdlib").join(d), &dir.join(d)); }
}

fn native(e: &Example) -> bool { e.files.iter().any(|f| f.role == Role::Binding) }

fn state_value(t: &Tmp, cell: &str, path: &str) -> Result<Value, String> {
    let r = zorn(&t.dir, &["--socket-dir", &t.rt(), "--json", "state", cell, "--path", path]);
    if r.code != 0 { return Err(format!("state {cell} --path {path}: exit {}: {}", r.code, r.stdout)); }
    Ok(envelope(&r, "state")["result"]["value"].clone())
}

fn step(t: &Tmp, args: &[&str]) -> Result<(), String> {
    let rt = t.rt();
    let mut full = vec!["--socket-dir", rt.as_str(), "--json"];
    full.extend_from_slice(args);
    let r = zorn(&t.dir, &full);
    if r.code == 0 { Ok(()) } else { Err(format!("zorn {}: exit {}: {}{}", args.join(" "), r.code, r.stdout, r.stderr)) }
}

fn expect_value(t: &Tmp, cell: &str, path: &str, want: &str) -> Result<(), String> {
    let got = state_value(t, cell, path)?;
    let want: Value = serde_json::from_str(want).map_err(|e| format!("expected value {want:?} is not JSON: {e}"))?;
    if got == want { Ok(()) } else { Err(format!("state {cell} {path}: expected {want}, got {got}")) }
}

fn start(t: &Tmp, e: &Example) -> Result<(), String> {
    let mut args = vec!["run", e.entry, "--detach", "--paused"];
    if native(e) { args.push("--allow-native"); }
    step(t, &args)
}

/// Checks one example as its `expect` says; `Err` describes the first difference.
fn check_example(e: &Example) -> Result<(), String> {
    let t = Tmp::new("ex");
    write_files(&t.dir, e);
    for f in e.files.iter().filter(|f| f.name.ends_with(".zorn")) {
        let r = zorn(&t.dir, &["--json", "fmt", f.name, "--check"]);
        if r.code == 0 { continue; }
        // A deliberately invalid contrast may fail to parse; everything else is canonical.
        let code = envelope(&r, "fmt")["error"]["code"].as_str().unwrap_or("").to_string();
        if !(matches!(e.expect, Expect::Diagnostic(_)) && code != "E_FMT_DIFF") {
            return Err(format!("{} is not canonical ({code}); run `zorn fmt {} --write`", f.name, f.name));
        }
    }
    match &e.expect {
        Expect::Output { stdout, status } => {
            let mut args = vec!["run", e.entry];
            if native(e) { args.push("--allow-native"); }
            let r = zorn(&t.dir, &args);
            if r.stdout != *stdout || r.code != i32::from(*status) {
                return Err(format!("zorn run: expected exit {status} and {stdout:?}, got exit {} and {:?}; stderr: {}", r.code, r.stdout, r.stderr));
            }
        }
        Expect::Check => {
            let r = zorn(&t.dir, &["--json", "check", e.entry]);
            if r.code != 0 { return Err(format!("zorn check: exit {}: {}", r.code, r.stdout)); }
        }
        Expect::Diagnostic(code) => {
            let r = zorn(&t.dir, &["--json", "check", e.entry]);
            let v = envelope(&r, "check");
            let first = v["diagnostics"].as_array().unwrap().iter().find(|d| d["severity"] == json!("error")).cloned().unwrap_or(Value::Null);
            if r.code != 1 || first["code"] != json!(code) {
                return Err(format!("zorn check: expected exit 1 with {code} first, got exit {}: {v}", r.code));
            }
            if let Some(topic) = doc::topic_for_code(code) && first["doc"]["topic"] != json!(topic) {
                return Err(format!("{code} does not link topic {topic}: {first}"));
            }
        }
        Expect::State { cell, ticks, path, value } => {
            start(&t, e)?;
            step(&t, &["tick", cell, &ticks.to_string()])?;
            expect_value(&t, cell, path, value)?;
            step(&t, &["stop", cell])?;
        }
        Expect::Patch { base, cell, ticks, path, before, after } => {
            let base = doc::examples().map(|(_, b)| b).find(|b| b.id == *base).ok_or("base example missing")?;
            write_files(&t.dir, base);
            write_files(&t.dir, e);
            start(&t, base)?;
            step(&t, &["tick", cell, &ticks.to_string()])?;
            expect_value(&t, cell, path, before)?;
            step(&t, &["verify", cell, e.entry])?;
            step(&t, &["patch", cell, e.entry, "--probation-ticks", "1"])?;
            step(&t, &["tick", cell, &ticks.to_string()])?;
            expect_value(&t, cell, path, after)?;
            step(&t, &["stop", cell])?;
        }
    }
    Ok(())
}

#[test]
fn every_example_checks_runs_or_patches_as_documented() {
    let all: Vec<&Example> = doc::examples().map(|(_, e)| e).collect();
    let next = AtomicUsize::new(0);
    let failures = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(e) = all.get(i) else { break };
                if let Err(why) = check_example(e) { failures.lock().unwrap().push(format!("{}: {why}", e.id)); }
            });
        }
    });
    let failures = failures.into_inner().unwrap();
    assert!(failures.is_empty(), "{} of {} examples failed:\n{}", failures.len(), all.len(), failures.join("\n"));
    eprintln!("{} examples checked", all.len());
}

#[test]
fn shown_commands_follow_each_examples_expectation() {
    for (_, e) in doc::examples() {
        let commands: Vec<String> = doc::render::commands(e).into_iter().map(|(c, _)| c).collect();
        let flag = if native(e) { " --allow-native" } else { "" };
        let expected_first = match &e.expect {
            Expect::Output { .. } => format!("zorn run {}{flag}", e.entry),
            Expect::Check | Expect::Diagnostic(_) => format!("zorn check {}", e.entry),
            Expect::State { .. } => format!("zorn run {} --detach --paused{flag}", e.entry),
            Expect::Patch { .. } => continue,
        };
        let first = commands.iter().find(|c| c.starts_with("zorn ")).unwrap();
        assert_eq!(*first, expected_first, "{}", e.id);
        for (c, d) in commands.iter().zip(e.stdlib) { assert_eq!(*c, doc::render::stdlib_copy(d)); }
    }
}
