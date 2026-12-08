//! The static navigation index (DESIGN.md §§3, 6 and 8.8): facts extracted from checked IR,
//! compared with independently recorded facts and the §8.8 contract vectors, plus the store's
//! determinism, verification, recovery, incremental update and rollback behavior.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use zorn_cli::navigation_index::{Base, IndexError, IndexStore, NavIndex, Outcome, QueryError, Report, SCHEMA, build_index, precheck};
use zorn_cli::output::Ctx;
use zorn_cli::pipeline;
use serde_json::{Value, json};

const CONTRACT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/projects/live-navigation-contract");

fn contract(path: &str) -> PathBuf { Path::new(CONTRACT).join(path) }

fn read_json(path: &str) -> Value {
    serde_json::from_slice(&fs::read(contract(path)).unwrap()).unwrap()
}

/// The canonical `ir.json` of a checked program or project.
fn ir_json(path: &Path) -> Vec<u8> {
    let mut ctx = Ctx::new(true, None);
    let ir = pipeline::check_file(&mut ctx, path.to_str().unwrap())
        .unwrap_or_else(|f| panic!("{} does not check: {:?}", path.display(), f.details));
    pipeline::finalize(&ir).unwrap().ir_json
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir()
            .join(format!("zorn-nav-{label}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

fn strip_source(rows: &Value) -> BTreeSet<String> {
    rows.as_array().unwrap().iter().map(|row| {
        let mut row = row.clone();
        row.as_object_mut().unwrap().remove("source");
        serde_json::to_string(&row).unwrap()
    }).collect()
}

fn index_definitions(index: &NavIndex) -> BTreeSet<String> {
    index.definitions().iter().map(|row| json!({"def": row.def, "span": row.span}).to_string()).collect()
}

fn index_rows<T: serde::Serialize>(rows: &[T]) -> BTreeSet<String> {
    rows.iter().map(|row| serde_json::to_value(row).unwrap().to_string()).collect()
}

fn assert_facts(index: &NavIndex, expected: &Value) {
    assert_eq!(index_definitions(index), strip_source(&expected["definitions"]), "definitions");
    assert_eq!(index_rows(index.calls()), strip_source(&expected["calls"]), "calls");
    assert_eq!(index_rows(index.accesses()), strip_source(&expected["accesses"]), "accesses");
}

fn base_for(ir_hash: &str) -> Base {
    Base { target: "game-1".into(), generation: 1, ir_hash: ir_hash.into(), commit_id: None }
}

fn ask(index: &NavIndex, query: Value) -> Value {
    let base = base_for(index.ir_hash());
    let request = json!({"schema": SCHEMA, "base": base, "query": query, "limit": 64});
    index.query(&serde_json::to_vec(&request).unwrap(), &base).unwrap()
}

fn items(result: &Value) -> Vec<Value> { result["items"].as_array().unwrap().clone() }

fn def(kind: &str, name: &str) -> Value { json!({"kind": kind, "name": name}) }

// ---- Facts --------------------------------------------------------------------------------------

#[test]
fn contract_program_facts_equal_the_recorded_facts() {
    let facts = read_json("facts.json");
    let index = build_index(&ir_json(&contract("source.zorn"))).unwrap();
    assert_eq!(index.ir_hash(), facts["contexts"]["live"]["base"]["ir_hash"]);
    assert_eq!(index.source().as_bytes(), fs::read(contract("source.zorn")).unwrap(), "canonical rendering");
    assert_facts(&index, &facts);
}

#[test]
fn contract_static_vectors() {
    let facts = read_json("facts.json");
    let vectors = read_json("vectors.json");
    let index = build_index(&ir_json(&contract("source.zorn"))).unwrap();
    let contexts = &facts["contexts"];
    let (mut checked, mut unauthorized) = (0, 0);
    for case in vectors["queries"].as_array().unwrap() {
        let kind = case["request"]["query"]["kind"].as_str().unwrap();
        if matches!(kind, "visible_objects" | "property_owners") { continue; }
        let name = case["name"].as_str().unwrap();
        let mut context = contexts["live"].clone();
        if let Some(over) = case.get("context") {
            for (key, value) in contexts[over.as_str().unwrap()].as_object().unwrap() { context[key] = value.clone(); }
        }
        // Authorization belongs to the serving view, before any identity is resolved (§8.8).
        if !context["scopes"].as_array().unwrap().iter().any(|s| s == "static") {
            assert_eq!(case["expect"]["error"]["code"], "E_NAVIGATION_DENIED", "{name}");
            unauthorized += 1;
            continue;
        }
        let mut request = json!({"schema": SCHEMA, "base": contexts["live"]["base"]});
        for (key, value) in case["request"].as_object().unwrap() { request[key] = value.clone(); }
        let mut expected = case["expect"].clone();
        if expected.get("status").is_some() {
            let mut with_base = json!({"base": request["base"]});
            for (key, value) in expected.as_object().unwrap() { with_base[key] = value.clone(); }
            expected = with_base;
        }
        let current: Base = serde_json::from_value(context["base"].clone()).unwrap();
        let actual = match index.query(&serde_json::to_vec(&request).unwrap(), &current) {
            Ok(result) => result,
            Err(QueryError::Refused(refusal)) => json!({"error": {"code": refusal.code, "details": refusal.details}}),
            Err(other) => panic!("{name}: {other:?}"),
        };
        assert_eq!(actual, expected, "{name}");
        checked += 1;
    }
    assert!(checked >= 20, "only {checked} static vectors ran");
    eprintln!("{checked} static vectors checked, {unauthorized} left to the view's authorization");
}

#[test]
fn requests_are_validated_before_facts_are_resolved() {
    let index = build_index(&ir_json(&contract("source.zorn"))).unwrap();
    let base = base_for(index.ir_hash());
    let refused = |request: &[u8]| match index.query(request, &base) {
        Err(QueryError::Refused(r)) => r.code,
        other => panic!("{other:?}"),
    };
    let symbols = json!({"kind": "symbols", "name": "draw"});
    let ok = json!({"schema": SCHEMA, "base": base, "query": symbols});
    assert_eq!(index.query(&serde_json::to_vec(&ok).unwrap(), &base).unwrap()["status"], "ok");
    // Duplicate keys, unknown members, floats and malformed bases.
    let text = serde_json::to_string(&ok).unwrap();
    assert_eq!(refused(text.replacen("{\"base\"", "{\"limit\":1,\"limit\":2,\"base\"", 1).as_bytes()), "E_BAD_REQUEST");
    let mut extra = ok.clone();
    extra["query"]["extra"] = json!(1);
    assert_eq!(refused(&serde_json::to_vec(&extra).unwrap()), "E_BAD_REQUEST");
    let mut float = ok.clone();
    float["offset"] = json!(1.0);
    assert_eq!(refused(&serde_json::to_vec(&float).unwrap()), "E_BAD_REQUEST");
    for (field, value) in [("ir_hash", json!(index.ir_hash().to_uppercase())), ("target", json!("bad id")), ("generation", json!(-1))] {
        let mut bad = ok.clone();
        bad["base"][field] = value;
        assert_eq!(refused(&serde_json::to_vec(&bad).unwrap()), "E_BAD_REQUEST", "{field}");
    }
    // A visual query is answered from renderer evidence, never from this index.
    let mut visual = ok.clone();
    visual["query"] = json!({"kind": "visible_objects", "frame": {"window": "w", "present": 1}});
    assert_eq!(index.query(&serde_json::to_vec(&visual).unwrap(), &base), Err(QueryError::NotStatic));
    // A view must not serve one program's base from another program's index.
    let other = base_for(&"0".repeat(64));
    let mut elsewhere = ok.clone();
    elsewhere["base"] = json!(other);
    assert_eq!(index.query(&serde_json::to_vec(&elsewhere).unwrap(), &other), Err(QueryError::WrongIndex));
}

#[test]
fn independent_fixture_facts_and_canonical_rendering() {
    let expected = read_json("index/expected.json");
    for program in ["base", "edited"] {
        let file = contract(&format!("index/{program}.zorn"));
        let index = build_index(&ir_json(&file)).unwrap();
        assert_eq!(index.source().as_bytes(), fs::read(&file).unwrap(), "{program} is canonical");
        assert_facts(&index, &expected[program]);
    }
}

#[test]
fn identical_leaves_with_different_owners_and_shared_callees() {
    let index = build_index(&ir_json(&contract("index/base.zorn"))).unwrap();
    let hp = ask(&index, json!({"kind": "symbols", "name": "hp"}));
    assert_eq!(hp["status"], "ambiguous");
    assert_eq!(items(&hp).iter().map(|row| row["def"]["name"].clone()).collect::<Vec<_>>(), [json!("Player.hp"), json!("Enemy.hp")]);
    let qualified = ask(&index, json!({"kind": "symbols", "name": "Enemy.hp", "def_kind": "field"}));
    assert_eq!((qualified["status"].as_str(), qualified["total"].as_u64()), (Some("ok"), Some(1)));

    let callers = ask(&index, json!({"kind": "calls", "def": def("function", "clamp"), "direction": "incoming"}));
    let names: Vec<_> = items(&callers).iter().map(|row| row["caller"]["name"].clone()).collect();
    assert_eq!(names, [json!("nudge"), json!("world.step")]);

    // Indirect state access: the state field is only reached through `inout` arguments.
    let writes = ask(&index, json!({"kind": "accesses", "def": def("field", "Player.pos"), "mode": "write"}));
    assert_eq!(items(&writes).iter().map(|row| row["access"].clone()).collect::<Vec<_>>(), [json!("possible")]);
    let direct = ask(&index, json!({"kind": "accesses", "def": def("field", "World.ticks"), "mode": "write"}));
    assert_eq!(items(&direct)[0]["access"], "direct");
}

#[test]
fn module_qualified_definitions() {
    let dir = TempDir::new("modules");
    fs::write(dir.0.join("app.zornproj"), r#"{"format":"zorn.project/v3","sources":["main.zorn"],"libraries":["paint.zornproj"]}"#).unwrap();
    fs::write(dir.0.join("paint.zornproj"), r#"{"format":"zorn.project/v3","name":"paint","sources":["paint.zorn"]}"#).unwrap();
    fs::write(dir.0.join("paint.zorn"), "pub struct Style {\n    fill: u8,\n}\n\npub fn plain() -> Style {\n    return Style { fill: 2u8 };\n}\n\npub fn mix(in style: Style) -> u8 {\n    return style.fill;\n}\n").unwrap();
    fs::write(dir.0.join("main.zorn"), "import paint;\n\nstruct Sprite {\n    fill: u8,\n    style: paint::Style,\n}\n\ncell game {\n    state: Sprite;\n}\n\nfn game.init() -> Sprite {\n    return Sprite { fill: 1u8, style: paint::plain() };\n}\n\nfn game.step(inout s: Sprite, _dt: f64) -> void {\n    s.fill = paint::mix(in s.style);\n}\n").unwrap();
    let index = build_index(&ir_json(&dir.0.join("app.zornproj"))).unwrap();

    let fill = ask(&index, json!({"kind": "symbols", "name": "fill"}));
    assert_eq!(fill["status"], "ambiguous");
    let mut owners: Vec<_> = items(&fill).iter().map(|row| row["def"]["name"].as_str().unwrap().to_string()).collect();
    owners.sort();
    assert_eq!(owners, ["Sprite.fill", "paint::Style.fill"]);
    let exact = ask(&index, json!({"kind": "symbols", "name": "paint::Style.fill"}));
    assert_eq!(exact["status"], "ok");

    let callers = ask(&index, json!({"kind": "calls", "def": def("function", "paint::mix"), "direction": "incoming"}));
    assert_eq!(items(&callers).len(), 1);
    assert_eq!(items(&callers)[0]["caller"], def("function", "game.step"));
    let span = items(&callers)[0]["span"].clone();
    let [start, end] = [span[0].as_u64().unwrap() as usize, span[1].as_u64().unwrap() as usize];
    assert_eq!(&index.source()[start..end], "paint::mix(in s.style)");

    let reads = ask(&index, json!({"kind": "accesses", "def": def("field", "paint::Style.fill"), "mode": "read"}));
    assert_eq!(items(&reads).len(), 1);
    assert_eq!(items(&reads)[0]["function"], def("function", "paint::mix"));
    let snippet = ask_snippet(&index, def("function", "paint::mix"));
    assert_eq!(snippet["text"], "pub fn paint::mix(in style: paint::Style) -> u8 {\n    return style.fill;\n}");
}

fn ask_snippet(index: &NavIndex, def: Value) -> Value {
    let base = base_for(index.ir_hash());
    let request = json!({"schema": SCHEMA, "base": base, "query": {"kind": "snippet", "def": def}});
    index.query(&serde_json::to_vec(&request).unwrap(), &base).unwrap()
}

// ---- Store --------------------------------------------------------------------------------------

fn names(report: &Report) -> BTreeSet<String> { report.recomputed.iter().map(|d| d.name.clone()).collect() }

fn files(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

#[test]
fn store_builds_loads_and_is_location_independent() {
    let base = ir_json(&contract("index/base.zorn"));
    let (one, two) = (TempDir::new("store-a"), TempDir::new("store-b"));
    let store = IndexStore::new(one.0.join("nav"));
    let (index, report) = store.open(&base, None).unwrap();
    assert_eq!(report.outcome, Outcome::Built);
    assert_eq!(report.rejected.as_deref(), Some("missing"));
    assert!(report.published && report.publish_error.is_none());
    assert_eq!((report.units, report.definitions, report.calls, report.accesses), (10, 19, 6, 26));
    assert_eq!(report.recomputed.len(), 10);
    assert_eq!(report.reused, 0);
    let path = store.path(index.ir_hash());
    assert_eq!(fs::read(&path).unwrap(), index.encoded());
    assert_eq!(report.disk_bytes, fs::metadata(&path).unwrap().len());
    assert_eq!(files(store.dir()), [format!("{}.zorn", index.ir_hash()), format!("{}.zornnav", index.ir_hash())],
        "the index and its canonical source, and no temporary files");
    assert_eq!(fs::read_to_string(store.source_path(index.ir_hash())).unwrap(), index.source());
    let json = serde_json::to_value(&report).unwrap();
    for key in ["units", "definitions", "calls", "accesses", "elapsed_us", "disk_bytes", "recomputed", "reused"] {
        assert!(json.get(key).is_some(), "report lacks {key}");
    }

    // The same IR opens the published index without recomputing anything.
    let (again, report) = store.open(&base, None).unwrap();
    assert_eq!(report.outcome, Outcome::Loaded);
    assert!(report.recomputed.is_empty());
    assert_eq!(again.encoded(), index.encoded());

    // A content-identical build elsewhere produces identical bytes and answers.
    let elsewhere = IndexStore::new(two.0.join("deeper").join("nav"));
    let (other, report) = elsewhere.open(&base, None).unwrap();
    assert_eq!(report.outcome, Outcome::Built);
    assert_eq!(other.encoded(), index.encoded());
    let query = json!({"kind": "accesses", "def": def("field", "World.enemy"), "mode": "read"});
    assert_eq!(ask(&other, query.clone()), ask(&index, query));
    assert_eq!(build_index(&base).unwrap().encoded(), index.encoded(), "store-free build");
}

#[test]
fn store_rejects_corrupt_and_mismatched_files() {
    let base = ir_json(&contract("index/base.zorn"));
    let edited = ir_json(&contract("index/edited.zorn"));
    let dir = TempDir::new("corrupt");
    let store = IndexStore::new(&dir.0);
    let (index, _) = store.open(&base, None).unwrap();
    let path = store.path(index.ir_hash());
    let good = index.encoded().to_vec();

    let mut flipped = good.clone();
    let last = flipped.len() - 2;
    flipped[last] ^= 1;
    let edited_index = build_index(&edited).unwrap();
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("checksum", flipped),
        ("checksum", good[..good.len() / 2].to_vec()),
        ("format", b"not an index".to_vec()),
        ("stale: ir_hash", edited_index.encoded().to_vec()),
        ("format", Vec::new()),
    ];
    for (reason, bytes) in cases {
        fs::write(&path, &bytes).unwrap();
        let (rebuilt, report) = store.open(&base, None).unwrap();
        assert_eq!(report.outcome, Outcome::Built, "{reason}");
        assert!(report.rejected.as_deref().is_some_and(|r| r.contains(reason)), "{reason}: {:?}", report.rejected);
        assert_eq!(rebuilt.encoded(), &good[..], "{reason}");
        assert_eq!(fs::read(&path).unwrap(), good, "{reason}: republished");
    }

    // IR bytes other than the canonical encoding have a different hash and are refused.
    let mut spaced = base.clone();
    spaced.push(b'\n');
    assert!(matches!(store.open(&spaced, None), Err(IndexError::InvalidIr(_))));
    assert!(matches!(store.open(b"{}", None), Err(IndexError::InvalidIr(_))));

    // A corrupt previous index supplies nothing; the update is a full build.
    fs::write(&path, b"garbage").unwrap();
    let (updated, report) = store.open(&edited, Some(index.ir_hash())).unwrap();
    assert_eq!(report.outcome, Outcome::Built);
    assert_eq!(report.reused, 0);
    assert_eq!(updated.encoded(), edited_index.encoded());

    // An unwritable store still serves a verified in-memory index.
    let blocked = dir.0.join("file");
    fs::write(&blocked, b"").unwrap();
    let (served, report) = IndexStore::new(blocked.join("nav")).open(&base, None).unwrap();
    assert!(!report.published && report.publish_error.is_some());
    assert_eq!(served.encoded(), &good[..]);
}

#[test]
fn edits_reuse_unchanged_declarations_and_rollback_resolves() {
    let base = ir_json(&contract("index/base.zorn"));
    let edited = ir_json(&contract("index/edited.zorn"));
    let expected = read_json("index/expected.json");
    let dir = TempDir::new("update");
    let store = IndexStore::new(&dir.0);
    let (old, _) = store.open(&base, None).unwrap();
    let old_answer = ask(&old, json!({"kind": "calls", "def": def("function", "clamp"), "direction": "incoming"}));

    let (new, report) = store.open(&edited, Some(old.ir_hash())).unwrap();
    assert_eq!(report.outcome, Outcome::Updated);
    assert_eq!(report.previous.as_deref(), Some(old.ir_hash()));
    let recomputed = names(&report);
    // The renamed field changes Enemy, its literal and its access; World embeds Enemy, so its type
    // hash and every signature mentioning World change too.
    // `clamp` moved to the end of the file; it and the rest kept their text and checked types.
    assert_eq!(recomputed, ["Enemy", "World", "world.init", "world.step"].map(String::from).into());
    assert_eq!(report.reused, 6);
    // Reuse is sound by construction: the result equals a cold build, including moved spans.
    assert_eq!(new.encoded(), build_index(&edited).unwrap().encoded());
    assert_facts(&new, &expected["edited"]);

    // The renamed field resolves under the new IR only.
    assert_eq!(ask(&new, json!({"kind": "symbols", "name": "Enemy.hp"}))["status"], "no_match");
    let renamed = ask(&new, json!({"kind": "accesses", "def": def("field", "Enemy.health"), "mode": "write"}));
    assert_eq!(renamed["total"], 1);
    let span = &items(&renamed)[0]["span"];
    assert_eq!(&new.source()[span[0].as_u64().unwrap() as usize..span[1].as_u64().unwrap() as usize], "w.enemy.health");
    let moved = ask_snippet(&new, def("function", "clamp"));
    assert!(moved["text"].as_str().unwrap().starts_with("fn clamp(value: i32) -> i32 {"));
    assert_eq!(moved["span"][1].as_u64().unwrap() as usize, new.source().trim_end().len());

    // Rolling back to the earlier generation serves its own index again.
    let (back, report) = store.open(&base, Some(new.ir_hash())).unwrap();
    assert_eq!(report.outcome, Outcome::Loaded);
    assert_eq!(back.encoded(), old.encoded());
    assert_eq!(ask(&back, json!({"kind": "calls", "def": def("function", "clamp"), "direction": "incoming"})), old_answer);
    assert_eq!(ask(&back, json!({"kind": "symbols", "name": "Enemy.health"}))["status"], "no_match");
    assert_eq!(files(&dir.0).len(), 4, "each generation's index and canonical source");
}

/// Every checked program and project of the repository indexes without an inconsistency, and its
/// rows lie inside the canonical rendering.
#[test]
fn every_checked_corpus_program_indexes() {
    let root = Path::new(CONTRACT).join("../../..");
    let mut stack: Vec<PathBuf> = ["examples", "stdlib", "tests/conformance", "tests/projects"].iter().map(|d| root.join(d)).collect();
    let (mut indexed, mut micros) = (0, 0u128);
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.to_str().unwrap().to_string();
            let project = name.ends_with(".zornproj");
            if path.is_dir() && !project { stack.push(path); continue; }
            if !project && !name.ends_with(".zorn") { continue; }
            // Negative cases, patches and fragments do not check; they have no generation to index.
            let mut ctx = Ctx::new(true, None);
            let Ok(ir) = pipeline::check_file(&mut ctx, &name) else { continue };
            let ir_json = pipeline::finalize(&ir).unwrap().ir_json;
            let started = std::time::Instant::now();
            let index = build_index(&ir_json).unwrap_or_else(|e| panic!("{name}: {e}"));
            micros += started.elapsed().as_micros();
            let length = index.source().len() as u64;
            let spans = index.definitions().iter().map(|r| r.span)
                .chain(index.calls().iter().map(|r| r.span)).chain(index.accesses().iter().map(|r| r.span));
            for [start, end] in spans { assert!(start <= end && end <= length, "{name}"); }
            indexed += 1;
        }
    }
    assert!(indexed >= 200, "only {indexed} programs indexed");
    eprintln!("indexed {indexed} programs in {micros} us");
}

/// Re-signs a payload the way the store does, so a test can forge a file with a valid checksum.
fn signed(payload: &Value) -> Vec<u8> {
    let payload = serde_json::to_vec(payload).unwrap();
    let digest: String = <sha2::Sha256 as sha2::Digest>::digest(&payload).iter().map(|b| format!("{b:02x}")).collect();
    let mut bytes = b"zorn.navigation-index/1\n".to_vec();
    bytes.extend_from_slice(digest.as_bytes());
    bytes.push(b'\n');
    bytes.extend_from_slice(&payload);
    bytes
}

fn payload(bytes: &[u8]) -> Value {
    let start = b"zorn.navigation-index/1\n".len() + 65;
    serde_json::from_slice(&bytes[start..]).unwrap()
}

#[test]
fn published_index_is_served_without_its_ir() {
    let base = ir_json(&contract("index/base.zorn"));
    let edited = ir_json(&contract("index/edited.zorn"));
    let dir = TempDir::new("load");
    let store = IndexStore::new(&dir.0);
    let (index, _) = store.open(&base, None).unwrap();
    let hash = index.ir_hash().to_string();

    let (served, read) = store.load(&hash).unwrap();
    assert_eq!(served.encoded(), index.encoded());
    assert_eq!(served.source(), index.source());
    assert_eq!((read.index_bytes, read.source_bytes), (index.encoded().len() as u64, index.source().len() as u64));
    let query = json!({"kind": "calls", "def": def("function", "clamp"), "direction": "incoming"});
    assert_eq!(ask(&served, query.clone()), ask(&index, query));
    let report = Report::served(&served, std::time::Instant::now());
    assert_eq!((report.outcome, report.published, report.units, report.reused), (Outcome::Loaded, true, 10, 10));

    let refused = |expect: &str| {
        let reason = store.load(&hash).err().unwrap_or_else(|| panic!("{expect}: served"));
        assert!(reason.contains(expect), "{expect}: {reason}");
    };
    assert_eq!(store.load(&"0".repeat(64)).err().as_deref(), Some("missing"));
    let path = store.path(&hash);
    let good = fs::read(&path).unwrap();

    // Another program's index under this hash, a broken checksum, and forged rows with a valid one.
    fs::write(&path, build_index(&edited).unwrap().encoded()).unwrap();
    refused("stale: ir_hash");
    let mut flipped = good.clone();
    let last = flipped.len() - 2;
    flipped[last] ^= 1;
    fs::write(&path, &flipped).unwrap();
    refused("checksum");
    let mut forged = payload(&good);
    forged["units"][0]["span"][1] = json!(forged["source_bytes"].as_u64().unwrap() + 1);
    fs::write(&path, signed(&forged)).unwrap();
    refused("stale: span");
    let mut forged = payload(&good);
    let caller = forged["units"].as_array().unwrap().iter().position(|u| !u["calls"].as_array().unwrap().is_empty()).unwrap();
    forged["units"][caller]["calls"] = json!([]);
    fs::write(&path, signed(&forged)).unwrap();
    refused("stale: reverse tables");
    let mut forged = payload(&good);
    forged["units"][5]["definitions"] = json!([]);
    fs::write(&path, signed(&forged)).unwrap();
    refused("stale");
    fs::write(&path, &good).unwrap();
    assert!(store.load(&hash).is_ok());

    // The canonical source beside it must match the digest the index records.
    let source = store.source_path(&hash);
    let mut text = fs::read(&source).unwrap();
    text[0] ^= 0x20;
    fs::write(&source, &text).unwrap();
    refused("stale: canonical source");
    fs::remove_file(&source).unwrap();
    refused("missing source");
    // Opening with the IR accepts the index and restores its source.
    let (_, report) = store.open(&base, None).unwrap();
    assert_eq!(report.outcome, Outcome::Loaded);
    assert!(store.load(&hash).is_ok());
}

#[test]
fn precheck_refuses_without_an_index() {
    let base = base_for(&"a".repeat(64));
    let request = |query: Value, base: &Base| serde_json::to_vec(&json!({"schema": SCHEMA, "base": base, "query": query})).unwrap();
    let symbols = json!({"kind": "symbols", "name": "clamp"});
    assert!(precheck(&request(symbols.clone(), &base), &base).is_ok());
    let other = Base { generation: base.generation + 1, ..base.clone() };
    match precheck(&request(symbols, &other), &base) {
        Err(QueryError::Refused(refusal)) => {
            assert_eq!(refusal.code, "E_NAVIGATION_STALE_BASE");
            assert_eq!(refusal.details, json!({"expected": other, "actual": base}));
        }
        other => panic!("{other:?}"),
    }
    let wrong_kind = json!({"kind": "calls", "def": def("field", "World.ticks"), "direction": "incoming"});
    assert!(matches!(precheck(&request(wrong_kind, &base), &base), Err(QueryError::Refused(r)) if r.code == "E_BAD_REQUEST"));
    let visual = json!({"kind": "visible_objects", "frame": {"window": "w", "present": 1}});
    assert_eq!(precheck(&request(visual, &other), &base), Err(QueryError::NotStatic), "permission before the base");
}
