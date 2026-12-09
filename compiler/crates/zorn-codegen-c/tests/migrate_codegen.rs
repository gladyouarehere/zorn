//! Migration lowering and patch bundles (ticket tk-c935fa): verified patches are built into bundles
//! and applied by the real in-process host (the mini host's patch mode), so the gates, the
//! migration, the invariant check, probation and rollback are the host's own.

mod common;

use std::path::PathBuf;

use zorn_check::{Options, PatchOutcome, Platform, verify_patch};
use zorn_codegen_c::{BuildOptions, BundleReport, CodegenError, PatchBuild, StackPolicy, build_patch_bundle};
use zorn_ir::ProgramIr;
use zorn_syntax::FileKind;
use common::*;
use serde_json::{Value, json};

/// A running program: its canonical IR (as a client fetches it from the host) and its bundle.
struct Live {
    ir: ProgramIr,
    hash: String,
    so: PathBuf,
    _dir: TempDir,
}

fn cc() -> &'static str { compilers().first().copied().expect("gcc or clang") }

fn live_with(source: &str, cc: &str, extra: &[&str]) -> Live {
    let checked = program(source);
    let fin = zorn_ir::finalize(&checked, None).unwrap();
    let ir = zorn_ir::parse(&fin.ir_json).unwrap();
    let dir = TempDir::new("live");
    let report = build(&ir, dir.path(), cc, "-O2", extra).unwrap_or_else(|e| panic!("base build: {e}\n{}", e.details));
    assert_eq!(report.manifest.ir_hash, fin.ir_hash);
    Live { ir, hash: fin.ir_hash, so: report.binary, _dir: dir }
}

fn live(source: &str) -> Live { live_with(source, cc(), &[]) }

impl Live {
    /// Substitutes `{{ir_hash}}` and `{{type_hash:Name}}` (tests/conformance/README.md).
    fn template(&self, source: &str) -> String {
        let mut source = source.replace("{{ir_hash}}", &self.hash);
        while let Some((_, rest)) = source.split_once("{{type_hash:") {
            let (name, _) = rest.split_once("}}").expect("unclosed type hash template");
            source = source.replace(&format!("{{{{type_hash:{name}}}}}"), &self.ir.types[name].type_hash);
        }
        source
    }

    fn verify(&self, patch: &str, grants: &[String]) -> PatchOutcome {
        let (ast, diags) = zorn_syntax::parse_program(patch, "patch.zorn");
        assert!(diags.iter().all(|d| d.severity != zorn_syntax::diag::Severity::Error), "parse: {diags:?}");
        let FileKind::Patch(p) = ast.unwrap().kind else { panic!("expected a patch") };
        let caps = zorn_ir::finalize(&self.ir, None).unwrap().manifest.caps;
        verify_patch(&self.ir, &caps, grants, &p, Platform::base(), &Options { warnings: false })
    }
}

/// A built patch bundle and the parameters of its `patch` request.
struct Built {
    report: BundleReport,
    params: Value,
    _dir: TempDir,
}

fn try_build_patch(live: &Live, source: &str, outcome: &PatchOutcome, cc: &str, extra: &[&str]) -> Result<Built, CodegenError> {
    let dir = TempDir::new("patch");
    let patch = PatchBuild::new(&live.ir, outcome, source)?;
    let opts = BuildOptions {
        cc: Some(cc.into()), opt: "-O2".into(), extra_cflags: extra.iter().map(|s| s.to_string()).collect(),
        stack: if extra.is_empty() { StackPolicy::Qualify } else { StackPolicy::Unqualified }, lineage: None,
    };
    let report = build_patch_bundle(&patch, Platform::base(), dir.path(), &opts)?;
    let params = json!({"so_path": report.binary, "ir_hash": report.manifest.ir_hash, "base_ir_hash": live.hash});
    Ok(Built { report, params, _dir: dir })
}

/// Verifies (must succeed) and builds a patch written as a template.
fn patch_with(live: &Live, template: &str, cc: &str, extra: &[&str]) -> Built {
    let source = live.template(template);
    let outcome = live.verify(&source, &[]);
    let errors: Vec<_> = outcome.diagnostics.iter().filter(|d| d.severity == zorn_syntax::diag::Severity::Error).collect();
    assert!(errors.is_empty(), "verify: {errors:?}");
    try_build_patch(live, &source, &outcome, cc, extra).unwrap_or_else(|e| panic!("patch build: {e}\n{}", e.details))
}

fn patch(live: &Live, template: &str) -> Built { patch_with(live, template, cc(), &[]) }

/// Runs the base for `ticks` steps, then each `(params, after)` through the host.
fn apply(live: &Live, ticks: u64, patches: &[(Value, u64)], sanitize: bool) -> Value {
    let out = apply_limited(live, ticks, patches, sanitize, None);
    assert!(out.get("patches").is_some(), "mini_host: {out}");
    out
}

/// [`apply`] with a quota on every allocation domain.
fn apply_limited(live: &Live, ticks: u64, patches: &[(Value, u64)], sanitize: bool, mem_limit: Option<u64>) -> Value {
    let mut args = vec!["--ticks".to_string(), ticks.to_string()];
    if let Some(limit) = mem_limit { args.extend(["--mem-limit".into(), limit.to_string()]); }
    for (params, after) in patches {
        args.extend(["--patch".into(), params.to_string()]);
        if *after > 0 { args.extend(["--after".into(), after.to_string()]); }
    }
    let run = run_cell(&live.so, sanitize, &args);
    assert_eq!(run.code, Some(0), "mini_host: {}\nstderr: {}", run.json, run.stderr);
    run.json
}

fn with_request(params: &Value, extra: Value) -> Value {
    let mut p = params.clone();
    for (k, v) in extra.as_object().unwrap() { p[k] = v.clone(); }
    p
}

const COUNTER: &str = "\
/// Persistent state of the counter cell.
struct CounterState {
    count: i64,
    step_size: i64,
}

cell counter {
    state: CounterState;
    caps: [];
    invariant: state.step_size > 0;
}

fn counter.init() -> CounterState {
    return CounterState { count: 0, step_size: 1 };
}

fn counter.step(inout s: CounterState, dt: f64) -> void {
    s.count = s.count + s.step_size;
}
";

const COUNTER_V2: &str = "\
patch counter base #{{ir_hash}} {
    struct CounterState {
        count: i64,
        step_size: i64,
        multiplier: i64,
    }

    invariant: state.step_size > 0;
    invariant: state.multiplier >= 1;

    migrate CounterState#{{type_hash:CounterState}} -> CounterState (old) {
        return CounterState { multiplier: 2, ..old };
    }

    fn counter.init() -> CounterState {
        return CounterState { count: 0, step_size: 1, multiplier: 2 };
    }

    fn counter.step(inout s: CounterState, dt: f64) -> void {
        s.count = s.count + s.step_size * s.multiplier;
    }
}
";

#[test]
fn worked_example_migrates_at_zero_and_one_probation_tick() {
    let live = live(COUNTER);
    let built = patch(&live, COUNTER_V2);
    let m = &built.report.manifest;
    assert_eq!(m.base_ir_hash.as_deref(), Some(live.hash.as_str()));
    let migration = m.migration.as_ref().expect("a migrating manifest");
    assert_eq!(migration.from_state_hash, live.ir.types["CounterState"].type_hash);
    assert_eq!(migration.to_state_hash, m.state_type_hash);
    let c = &built.report.generated.c_source;
    assert!(c.contains(&format!(".migrate_from_hash = \"{}\"", migration.from_state_hash)), "{c}");
    assert!(c.contains(".migrate = zorn_g_migrate,"));
    let old_name = format!("zorn_o_CounterState_{}", &migration.from_state_hash[..8]);
    assert!(c.contains(&format!("_Static_assert(sizeof({old_name}) == 16")), "old layout proof missing");

    for (probation, count) in [(0, 420), (1, 422)] {
        for sanitize in [false, true] {
            if sanitize && probation == 0 { continue; }
            let params = with_request(&built.params, json!({"probation_ticks": probation}));
            let out = apply(&live, 420, &[(params, 0)], sanitize);
            assert_eq!(out["before"]["result"]["value"], json!({"count": 420, "step_size": 1}));
            let p = &out["patches"][0];
            assert_eq!(p["reply"]["ok"], true, "{p}");
            assert_eq!(p["reply"]["result"], json!({"old_gen": 1, "new_gen": 2, "migrated": true, "probation_ticks": probation}));
            assert_eq!(p["state"]["result"]["value"], json!({"count": count, "step_size": 1, "multiplier": 2}), "{p}");
            assert_eq!(p["old_digest_before"], p["old_digest_after"], "the old state was written");
            assert_eq!(p["old_state_is_live"], false);
        }
    }
}

// ----- tests/conformance/patch ---------------------------------------------------------------------

/// Runs the apply part of one corpus case; returns a failure description, or `None` on success.
fn corpus_case(dir: &std::path::Path, cc: &str, sanitize: bool) -> Option<String> {
    let name = dir.file_name().unwrap().to_string_lossy().to_string();
    let expect: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("expect.json")).unwrap()).unwrap();
    if expect["verify"] != "ok" { return None; }
    let extra: &[&str] = if sanitize { SANITIZE } else { &[] };
    let tag = format!("{name} [{cc}{}]", if sanitize { " asan" } else { "" });
    let live = live_with(&std::fs::read_to_string(dir.join("base.zorn")).unwrap(), cc, extra);
    let source = live.template(&std::fs::read_to_string(dir.join("patch.zorn")).unwrap());
    let request = expect.get("request").cloned().unwrap_or(json!({}));
    let grants: Vec<String> = request["grant"].as_array().map_or(Vec::new(), |g| g.iter().map(|c| c.as_str().unwrap().into()).collect());
    let outcome = live.verify(&source, &grants);
    if let Some(d) = outcome.diagnostics.iter().find(|d| d.severity == zorn_syntax::diag::Severity::Error) {
        return Some(format!("{tag}: verification failed: {} {}", d.code, d.message));
    }
    let built = match try_build_patch(&live, &source, &outcome, cc, extra) {
        Ok(b) => b,
        Err(e) => return Some(format!("{tag}: build failed: {e}\n{}", e.details)),
    };
    let ticks = expect["ticks_before"].as_u64().unwrap_or(0);
    let out = apply(&live, ticks, &[(with_request(&built.params, request), 0)], sanitize);
    let p = &out["patches"][0];
    let migrating = built.report.manifest.migration.is_some();
    let fail = |why: &str| Some(format!("{tag}: {why}\nresult: {p}"));
    let apply = &expect["apply"];
    if apply.get("ok") == Some(&json!(true)) {
        if p["reply"]["ok"] != true { return fail("expected success"); }
        if !subset(&apply["state_after"], &p["state"]["result"]["value"]) { return fail(&format!("expected state {}", apply["state_after"])); }
        // A code-only swap uses the state in place; a migration must leave it untouched.
        if migrating && p["old_digest_before"] != p["old_digest_after"] { return fail("the pre-patch state was written"); }
    } else {
        let error = &p["reply"]["error"];
        if p["reply"]["ok"] != false || error["code"] != apply["error"] { return fail(&format!("expected {}", apply["error"])); }
        if error["details"]["rolled_back"] != apply["rolled_back"] { return fail(&format!("expected rolled_back {}", apply["rolled_back"])); }
        if p["state"]["result"]["value"] != out["before"]["result"]["value"] { return fail("the pre-request state changed"); }
        // A rolled-back code-only swap restores its snapshot clone instead.
        if migrating && (p["old_digest_before"] != p["old_digest_after"] || p["old_state_is_live"] != true) {
            return fail("the pre-request state is not live and unchanged");
        }
    }
    None
}

fn corpus(cc: &str, sanitize: bool) {
    let root = repo().join("tests/conformance/patch");
    let mut dirs: Vec<_> = std::fs::read_dir(&root).unwrap().filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.is_dir()).collect();
    dirs.sort();
    assert!(dirs.len() >= 40, "patch corpus not found");
    mini_host(sanitize);
    let queue = std::sync::Mutex::new(dirs.clone());
    let failures = std::sync::Mutex::new(Vec::new());
    let jobs = std::thread::available_parallelism().map_or(4, |n| n.get()).min(16);
    std::thread::scope(|s| {
        for _ in 0..jobs {
            s.spawn(|| loop {
                let Some(dir) = queue.lock().unwrap().pop() else { break };
                if let Some(f) = corpus_case(&dir, cc, sanitize) { failures.lock().unwrap().push(f); }
            });
        }
    });
    let mut failures = failures.into_inner().unwrap();
    failures.sort();
    assert!(failures.is_empty(), "{} of {} cases failed:\n{}", failures.len(), dirs.len(), failures.join("\n\n"));
}

#[test]
fn patch_corpus_gcc() {
    if !have("gcc") { eprintln!("notice: gcc not found; skipped"); return; }
    corpus("gcc", false);
}

#[test]
fn patch_corpus_clang() {
    if !have("clang") { eprintln!("notice: clang not found; skipped"); return; }
    corpus("clang", false);
}

#[test]
fn patch_corpus_sanitized() {
    corpus(cc(), true);
}

#[test]
#[ignore = "run explicitly via make test-diff-cc"]
fn differential_key_patches() {
    assert!(have("gcc") && have("clang"), "both gcc and clang are required");
    let scratch = TempDir::new("diff-patch-exports");
    let script = scratch.path().join("exports.map");
    std::fs::write(&script, "{ global: zorn_cell_describe; local: *; };\n").unwrap();
    let link_flag = format!("-Wl,--version-script={}", script.display());
    let root = repo().join("tests/conformance/patch");
    for name in ["code_only", "added_field", "probation_trap", "migration_trap", "bytes_migration_trap"] {
        let dir = root.join(name);
        let base = std::fs::read_to_string(dir.join("base.zorn")).unwrap();
        let template = std::fs::read_to_string(dir.join("patch.zorn")).unwrap();
        let expected: Value = serde_json::from_slice(&std::fs::read(dir.join("expect.json")).unwrap()).unwrap();
        for sanitize in [false, true] {
            let mode = if sanitize { "ASan+UBSan" } else { "-O2" };
            let mut observed = Vec::new();
            for cc in ["gcc", "clang"] {
                let mut extra = if sanitize { SANITIZE.to_vec() } else { Vec::new() };
                if sanitize { extra.push(&link_flag); }
                let live = live_with(&base, cc, &extra);
                let built = patch_with(&live, &template, cc, &extra);
                let params = with_request(&built.params, expected["request"].clone());
                let mut cmd = std::process::Command::new("timeout");
                cmd.arg("60s").arg(mini_host(sanitize)).arg(&live.so)
                    .arg("--ticks").arg(expected["ticks_before"].as_u64().unwrap_or(0).to_string())
                    .arg("--patch").arg(params.to_string());
                if sanitize {
                    cmd.env("ASAN_OPTIONS", "detect_leaks=1:abort_on_error=1");
                    cmd.env("UBSAN_OPTIONS", "halt_on_error=1:print_stacktrace=1");
                }
                let run = cmd.output().expect("run mini host");
                let stderr = String::from_utf8_lossy(&run.stderr);
                assert!(run.status.success() && !stderr.contains("AddressSanitizer") &&
                        !stderr.contains("LeakSanitizer") && !stderr.contains("runtime error:"),
                        "{name} [{cc} {mode}]: mini host exited {}: {stderr}", run.status);
                // These workloads emit no stdout. The single JSON report must be the whole stream.
                assert!(run.stdout.starts_with(b"{\"before\":"), "{name} [{cc} {mode}]: unexpected stdout: {:?}", run.stdout);
                let out: Value = serde_json::from_slice(&run.stdout).expect("mini host JSON report");
                let p = &out["patches"][0];
                let apply = &expected["apply"];
                if apply["ok"] == true {
                    assert_eq!(p["reply"]["ok"], true, "{name} [{cc} {mode}]: {out}");
                    assert!(subset(&apply["state_after"], &p["state"]["result"]["value"]), "{name} [{cc} {mode}]: {out}");
                } else {
                    assert_eq!(p["reply"]["error"]["code"], apply["error"], "{name} [{cc} {mode}]: {out}");
                    assert_eq!(p["reply"]["error"]["details"]["rolled_back"], apply["rolled_back"], "{name} [{cc} {mode}]: {out}");
                    assert_eq!(p["state"]["result"]["value"], out["before"]["result"]["value"], "{name} [{cc} {mode}]: {out}");
                }
                if built.report.manifest.migration.is_some() {
                    assert_eq!(p["old_digest_before"], p["old_digest_after"], "{name} [{cc} {mode}]: migration modified old state");
                }
                // Raw state digests include allocator addresses. Compare the reflected state,
                // complete patch reply (including fault site), and whether the old state is live.
                observed.push(json!({"before": out["before"], "reply": p["reply"], "state": p["state"], "stderr": run.stderr,
                                     "old_state_is_live": p["old_state_is_live"]}));
            }
            assert_eq!(observed[0], observed[1], "{name} [{mode}]: GCC and Clang observations differ");
        }
        eprintln!("differential patch: {name} matched with GCC and Clang, plain and ASan+UBSan");
    }
}

// ----- slot-preserving arena migration ------------------------------------------------------------

const CELLS: &str = "\
struct Cell {
    d: i64,
    v: i64,
}

struct Cells {
    cells: Arena<Cell>,
    seq: i64,
    last: Option<Handle<Cell>>,
}

cell counter {
    state: Cells;
    caps: [];
}

fn counter.init() -> Cells {
    let mut cells: Arena<Cell> = arena_new();
    let h0 = arena_alloc(inout cells, Cell { d: 1, v: 0 });
    let h1 = arena_alloc(inout cells, Cell { d: 2, v: 0 });
    let h2 = arena_alloc(inout cells, Cell { d: 3, v: 0 });
    let h3 = arena_alloc(inout cells, Cell { d: 4, v: 0 });
    let h4 = arena_alloc(inout cells, Cell { d: 5, v: 0 });
    let h5 = arena_alloc(inout cells, Cell { d: 6, v: 0 });
    let h6 = arena_alloc(inout cells, Cell { d: 7, v: 0 });
    assert arena_free(inout cells, h1);
    assert arena_free(inout cells, h4);
    return Cells { cells: move cells, seq: 0, last: None };
}

fn counter.step(inout s: Cells, dt: f64) -> void {
    s.seq += 1;
    s.last = Some(arena_alloc(inout s.cells, Cell { d: s.seq + 10, v: 0 }));
}
";

/// Earlier occupied slots convert successfully; `d` selects the slot that divides by zero.
const CELLS_TRAP: &str = "\
patch counter base #{{ir_hash}} {
    migrate Cell#{{type_hash:Cell}} -> Cell (old) {
        return Cell { v: 600 / (old.d - {{d}}), ..old };
    }
}
";

const CELLS_OK: &str = "\
patch counter base #{{ir_hash}} {
    migrate Cell#{{type_hash:Cell}} -> Cell (old) {
        return Cell { v: old.d * 100, ..old };
    }
}
";

#[test]
fn trap_on_a_later_element_rejects_and_a_retry_matches_a_fresh_run() {
    let live = live(CELLS);
    let [bad_at_5, bad_at_6] = [6, 7].map(|d| patch(&live, &CELLS_TRAP.replace("{{d}}", &d.to_string())));
    let good = patch(&live, CELLS_OK);
    for sanitize in [false, true] {
        let out = apply(&live, 0, &[
            (bad_at_5.params.clone(), 0), (bad_at_6.params.clone(), 2), (good.params.clone(), 0),
        ], sanitize);
        let before = &out["before"]["result"]["value"];
        let items: Vec<_> = before["cells"]["items"].as_array().unwrap().iter()
            .map(|i| (i["handle"]["index"].as_u64().unwrap(), i["value"]["d"].as_i64().unwrap()))
            .collect();
        assert_eq!(items, [(0, 1), (2, 3), (3, 4), (5, 6), (6, 7)], "holes at 1 and 4: {before}");

        let patches = out["patches"].as_array().unwrap();
        let func = format!("migrate Cell#{} -> Cell", &live.ir.types["Cell"].type_hash[..8]);
        for (failed, d) in patches[..2].iter().zip([6, 7]) {
            let error = &failed["reply"]["error"];
            assert_eq!(error["code"], "E_MIGRATION_TRAP", "{failed}");
            assert_eq!(error["details"]["rolled_back"], false);
            let fault = &error["details"]["fault"];
            assert_eq!(fault["trap"], "TRAP_DIV_ZERO", "{fault}");
            assert_eq!(fault["phase"], "migrate");
            assert_eq!(fault["function"], func.as_str(), "{fault}");
            assert_eq!(fault["expr"], format!("600 / (old.d - {d})").as_str(), "{fault}");
            assert_eq!((fault["line"].as_u64(), fault["column"].as_u64()), (Some(3), Some(26)), "{fault}");
            // Values, holes and generations are those of the old state, which was never written.
            assert_eq!(&failed["state"]["result"]["value"], before);
            assert_eq!(failed["old_digest_before"], failed["old_digest_after"]);
            assert_eq!(failed["old_state_is_live"], true);
            assert_eq!(failed["generation"], 1);
        }

        // The old code continues on the old free list: the next allocations reuse slot 4, then 1.
        let reference = apply(&live, 2, &[(good.params.clone(), 0)], sanitize);
        let failed = &patches[1];
        assert_eq!(failed["state_later"]["result"]["value"], reference["before"]["result"]["value"]);
        let later = &failed["state_later"]["result"]["value"];
        assert_eq!(later["last"], json!({"some": {"index": 1, "gen": 3}}), "{later}");

        // A valid retry produces exactly what it produces without the failed attempt.
        let retry = &patches[2];
        assert_eq!(retry["reply"]["ok"], true, "{retry}");
        assert_eq!(retry["old_digest_before"], retry["old_digest_after"], "retry modified the old arena");
        let fresh = &reference["patches"][0];
        assert_eq!(fresh["reply"]["ok"], true, "{fresh}");
        assert_eq!(retry["state"]["result"]["value"], fresh["state"]["result"]["value"]);
        let value = &retry["state"]["result"]["value"];
        let cells = &value["cells"];
        // Every element but the one the probation tick allocated was converted.
        for item in cells["items"].as_array().unwrap().iter().filter(|i| i["handle"] != value["last"]["some"]) {
            assert_eq!(item["value"]["v"].as_i64().unwrap(), item["value"]["d"].as_i64().unwrap() * 100, "{cells}");
        }
    }
}

#[test]
fn identity_migration_clones_independent_arena_buffers() {
    let live = live(CELLS);
    let built = patch(&live, "\
patch counter base #{{ir_hash}} {
    migrate Cells#{{type_hash:Cells}} -> Cells (old) {
        return Cells { seq: old.seq + 10, ..old };
    }

    fn counter.step(inout s: Cells, dt: f64) -> void {
        assert arena_free(inout s.cells, unwrap(s.last));
        s.last = Some(arena_alloc(inout s.cells, Cell { d: 99, v: 42 }));
    }
}
");
    for sanitize in [false, true] {
        let out = apply(&live, 1, &[(built.params.clone(), 0)], sanitize);
        let before = &out["before"]["result"]["value"];
        let p = &out["patches"][0];
        let after = &p["state"]["result"]["value"];
        assert_eq!(p["reply"]["result"]["migrated"], true, "{p}");
        // Reusing an occupied slot exercises writes to both buffers without growing the arena.
        assert_eq!(before["last"], json!({"some": {"index": 4, "gen": 3}}));
        assert_eq!(after["last"], json!({"some": {"index": 4, "gen": 5}}));
        assert_eq!(after["cells"]["items"][3], json!({
            "handle": {"index": 4, "gen": 5}, "value": {"d": 99, "v": 42},
        }));
        assert_eq!(p["old_digest_before"], p["old_digest_after"], "probation modified the old arena");
    }
}

const PARTICLES: &str = "\
struct Vec2 {
    x: f64,
    y: f64,
}

struct Particle {
    pos: Vec2,
    mass: i64,
}

struct World {
    parts: Arena<Particle>,
    hero: Handle<Particle>,
    target: Option<Handle<Particle>>,
    ids: [Handle<Particle>; 3],
    next: [Option<Handle<Particle>>; 2],
    tick: i64,
}

cell sim {
    state: World;
    caps: [];
}

fn spawn(inout parts: Arena<Particle>, mass: i64) -> Handle<Particle> {
    let x = cast<f64>(mass);
    return arena_alloc(inout parts, Particle { pos: Vec2 { x: x, y: -x }, mass: mass });
}

fn sim.init() -> World {
    let mut parts: Arena<Particle> = arena_new();
    let p0 = spawn(inout parts, 10);
    let p1 = spawn(inout parts, 11);
    let p2 = spawn(inout parts, 12);
    let p3 = spawn(inout parts, 13);
    let p4 = spawn(inout parts, 14);
    let p5 = spawn(inout parts, 15);
    assert arena_free(inout parts, p1);
    assert arena_free(inout parts, p3);
    assert arena_free(inout parts, p4);
    let q = spawn(inout parts, 16);
    return World { parts: move parts, hero: p5, target: Some(q), ids: [p0, p2, q], next: [None; 2], tick: 0 };
}

fn sim.step(inout s: World, dt: f64) -> void {
    s.tick += 1;
    s.parts[s.hero].mass += 1;
}
";

/// Code-only: the next two allocations on the unmigrated arena.
const PARTICLES_PROBE: &str = "\
patch sim base #{{ir_hash}} {
    fn sim.step(inout s: World, dt: f64) -> void {
        if is_none(s.next[0]) {
            let a = spawn(inout s.parts, 20);
            let b = spawn(inout s.parts, 21);
            s.next = [Some(a), Some(b)];
        }
    }
}
";

const PARTICLES_V2: &str = "\
patch sim base #{{ir_hash}} {
    struct Particle {
        pos: Vec2,
        vel: Vec2,
        mass: i64,
        charge: i64,
    }

    migrate Particle#{{type_hash:Particle}} -> Particle (old) {
        return Particle { vel: Vec2 { x: 0.5, y: 0.25 }, charge: old.mass * 2, ..old };
    }

    fn spawn(inout parts: Arena<Particle>, mass: i64) -> Handle<Particle> {
        let x = cast<f64>(mass);
        return arena_alloc(inout parts, Particle { pos: Vec2 { x: x, y: -x }, vel: Vec2 { x: 0.0, y: 0.0 }, mass: mass, charge: 0 });
    }

    fn sim.step(inout s: World, dt: f64) -> void {
        if is_none(s.next[0]) {
            let a = spawn(inout s.parts, 20);
            let b = spawn(inout s.parts, 21);
            s.next = [Some(a), Some(b)];
        }
        let h = unwrap(s.target);
        assert s.parts[h].mass == 16;
        assert s.parts[s.ids[2]].charge == 32;
    }
}
";

#[test]
fn particle_arena_keeps_handles_free_list_and_old_state() {
    let live = live(PARTICLES);
    let probe = patch(&live, PARTICLES_PROBE);
    let v2 = patch(&live, PARTICLES_V2);
    let c = &v2.report.generated.c_source;
    assert!(c.contains("ctx->api->arena_clone_shape(ctx, old, out, 48u, 8u,"), "arena conversion with the new element size");
    for sanitize in [false, true] {
        let reference = apply(&live, 3, &[(probe.params.clone(), 0)], sanitize);
        let expected_next = &reference["patches"][0]["state"]["result"]["value"]["next"];
        assert_eq!(expected_next, &json!([{"some": {"index": 3, "gen": 3}}, {"some": {"index": 1, "gen": 3}}]));

        let out = apply(&live, 3, &[(v2.params.clone(), 0)], sanitize);
        let before = &out["before"]["result"]["value"];
        let p = &out["patches"][0];
        assert_eq!(p["reply"]["ok"], true, "{p}");
        assert_eq!(p["reply"]["result"]["migrated"], true);
        assert_eq!(p["old_digest_before"], p["old_digest_after"], "the old state is bit-for-bit unchanged");
        let after = &p["state"]["result"]["value"];
        // Every handle stored in the state, including the one inside the Option, is unchanged and
        // still names the same particle.
        for field in ["hero", "target", "ids"] { assert_eq!(after[field], before[field], "{field}"); }
        let old_items = before["parts"]["items"].as_array().unwrap();
        let new_items = after["parts"]["items"].as_array().unwrap();
        let migrated: Vec<_> = new_items.iter().filter(|i| old_items.iter().any(|o| o["handle"] == i["handle"])).collect();
        assert_eq!(migrated.len(), old_items.len());
        for (old, new) in old_items.iter().zip(migrated) {
            assert_eq!(old["handle"], new["handle"]);
            let (o, n) = (&old["value"], &new["value"]);
            assert_eq!((&n["pos"], &n["mass"]), (&o["pos"], &o["mass"]));
            assert_eq!(n["vel"], json!({"x": 0.5, "y": 0.25}));
            assert_eq!(n["charge"].as_i64(), o["mass"].as_i64().map(|m| m * 2));
        }
        // The probation tick allocated through the migrated free list: the same next handles.
        assert_eq!(&after["next"], expected_next, "{after}");
    }
}

const TWO_ARENAS: &str = "\
struct P {
    m: i64,
}

struct Two {
    a: Arena<P>,
    b: Arena<P>,
    ha: Handle<P>,
    hb: Handle<P>,
}

cell two {
    state: Two;
    caps: [];
}

fn two.init() -> Two {
    let mut a: Arena<P> = arena_new();
    let mut b: Arena<P> = arena_new();
    let ha = arena_alloc(inout a, P { m: 1 });
    let hb = arena_alloc(inout b, P { m: 2 });
    return Two { a: move a, b: move b, ha: ha, hb: hb };
}

fn two.step(inout s: Two, dt: f64) -> void {
}
";

#[test]
fn arenas_with_identical_handle_bits_keep_their_own_values() {
    let live = live(TWO_ARENAS);
    let built = patch(&live, "\
patch two base #{{ir_hash}} {
    struct P {
        m: i64,
        m10: i64,
    }

    migrate P#{{type_hash:P}} -> P (old) {
        return P { m10: old.m * 10, ..old };
    }

    fn two.init() -> Two {
        let mut a: Arena<P> = arena_new();
        let mut b: Arena<P> = arena_new();
        let ha = arena_alloc(inout a, P { m: 1, m10: 10 });
        let hb = arena_alloc(inout b, P { m: 2, m10: 20 });
        return Two { a: move a, b: move b, ha: ha, hb: hb };
    }
}
");
    let out = apply(&live, 0, &[(built.params, 0)], false);
    let v = &out["patches"][0]["state"]["result"]["value"];
    assert_eq!(v["ha"], v["hb"], "both handles have the same bits");
    assert_eq!(v["a"]["items"], json!([{"handle": {"index": 0, "gen": 1}, "value": {"m": 1, "m10": 10}}]), "{v}");
    assert_eq!(v["b"]["items"], json!([{"handle": {"index": 0, "gen": 1}, "value": {"m": 2, "m10": 20}}]), "{v}");
}

// ----- bundles ----------------------------------------------------------------------------------------

#[test]
fn bundles_carry_lineage_qualify_and_build_cleanly_with_every_compiler() {
    let live = live(COUNTER);
    for cc in compilers() {
        let built = patch_with(&live, COUNTER_V2, cc, &[]);
        let r = &built.report;
        assert_eq!(r.cc_output, "", "{cc} printed diagnostics");
        let stack = r.stack.as_ref().expect("a qualified build");
        let checked: Vec<_> = stack.checked.iter().map(|f| f.function.as_str()).collect();
        for f in ["zorn_g_migrate", "zorn_m_1"] {
            assert!(r.generated.checked_functions.iter().any(|c| c == f), "{f} is not a checked activation");
            assert!(checked.contains(&f) || stack.unchecked.iter().all(|u| u.function != f), "{cc}: {f}: {checked:?}");
        }
        assert_eq!(r.symbols.exported, ["zorn_cell_describe"]);
        let manifest: Value = serde_json::from_slice(&std::fs::read(r.dir.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest["base_ir_hash"], live.hash.as_str());
        assert_eq!(manifest["migration"]["plan"][1]["kind"], "user");
        assert_eq!(manifest["migration"]["plan"][0]["kind"], "identity");
    }
}

#[test]
fn different_migrations_of_the_same_program_never_share_a_binary() {
    let live = live(COUNTER);
    let two = patch(&live, COUNTER_V2);
    let three = patch(&live, &COUNTER_V2.replace("multiplier: 2, ..old", "multiplier: 3, ..old"));
    let (a, b) = (&two.report, &three.report);
    assert_eq!(a.manifest.ir_hash, b.manifest.ir_hash, "the same merged program");
    assert_eq!(
        std::fs::read(a.dir.join("ir.json")).unwrap(),
        std::fs::read(b.dir.join("ir.json")).unwrap(),
        "different migrations must publish identical canonical IR bytes for the same program",
    );
    assert_ne!(a.bundle_hash, b.bundle_hash);
    assert_ne!(a.binary.file_name(), b.binary.file_name());
    let code_only = patch(&live, "\
patch counter base #{{ir_hash}} {
    fn counter.step(inout s: CounterState, dt: f64) -> void {
        s.count = s.count + 2 * s.step_size;
    }
}
");
    let c = &code_only.report.generated.c_source;
    assert!(c.contains(".migrate_from_hash = NULL,\n    .migrate = NULL,"), "a code-only patch has no migration");
    assert_eq!(code_only.report.manifest.base_ir_hash.as_deref(), Some(live.hash.as_str()));
    assert!(code_only.report.manifest.migration.is_none());
}

#[test]
fn a_layout_mismatch_in_the_base_ir_fails_the_c_build() {
    let live = live(COUNTER);
    let source = live.template(COUNTER_V2);
    let outcome = live.verify(&source, &[]);
    let mut tampered = live.ir.clone();
    let state = tampered.types.get_mut("CounterState").unwrap();
    state.size = 24;
    let mut build = PatchBuild::new(&live.ir, &outcome, &source).unwrap();
    build.base = &tampered;
    let dir = TempDir::new("mismatch");
    let opts = BuildOptions { cc: Some(cc().into()), ..BuildOptions::default() };
    let err = build_patch_bundle(&build, Platform::base(), dir.path(), &opts).expect_err("the build must fail");
    assert_eq!(err.code, "E_CC_FAILED");
    let output = err.details["output"].as_str().unwrap();
    assert!(output.contains("IDL sizeof mismatch") && output.contains("CounterState#"), "{output}");
}

const MANY: &str = "\
struct Weight {
    g: i64,
}

struct Cell {
    d: i64,
    w: Weight,
}

struct Many {
    cells: Arena<Cell>,
    n: i64,
}

cell many {
    state: Many;
    caps: [];
}

fn many.init() -> Many {
    let mut cells: Arena<Cell> = arena_new();
    for i in 0..1000 {
        let h = arena_alloc(inout cells, Cell { d: i, w: Weight { g: i * 2000 } });
    }
    return Many { cells: move cells, n: 0 };
}

fn many.step(inout s: Many, dt: f64) -> void {
    s.n += 1;
}
";

/// `Weight` gains fields through a user conversion; `Cell`, `Arena<Cell>` and `Many` are derived.
const MANY_V2: &str = "\
patch many base #{{ir_hash}} {
    struct Weight {
        g: i64,
        kg: i64,
        lb: i64,
        oz: i64,
    }

    migrate Weight#{{type_hash:Weight}} -> Weight (old) {
        return Weight { kg: old.g / 1000, lb: 0, oz: 0, ..old };
    }

    fn many.init() -> Many {
        let mut cells: Arena<Cell> = arena_new();
        return Many { cells: move cells, n: 0 };
    }
}
";

#[test]
fn derived_arena_conversion_and_its_trap_sites() {
    let live = live(MANY);
    let built = patch(&live, MANY_V2);
    let kinds: Vec<_> = built.report.manifest.migration.as_ref().unwrap().plan.iter()
        .map(|s| (s.to_type.as_str(), format!("{:?}", s.kind))).collect();
    for want in [("Weight", "User"), ("Cell", "DerivedStruct"), ("Arena<Cell>", "Arena"), ("Many", "DerivedStruct")] {
        assert!(kinds.iter().any(|(t, k)| (*t, k.as_str()) == want), "{want:?} in {kinds:?}");
    }
    let out = apply(&live, 1, &[(with_request(&built.params, json!({"probation_ticks": 0})), 0)], true);
    let p = &out["patches"][0];
    assert_eq!(p["reply"]["ok"], true, "{p}");
    let items = p["state"]["result"]["value"]["cells"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 1000);
    for (i, item) in items.iter().enumerate() {
        assert_eq!(item["handle"], json!({"index": i, "gen": 1}));
        assert_eq!(item["value"], json!({"d": i, "w": {"g": i * 2000, "kg": i * 2, "lb": 0, "oz": 0}}));
    }

    // A quota that the old state fits but the converted arena does not: the clone traps with
    // TRAP_OOM at the site of the derived arena conversion, and the old state stays live.
    let mut seen = false;
    for limit in (30_000..60_000).step_by(1_000) {
        let out = apply_limited(&live, 1, &[(built.params.clone(), 0)], false, Some(limit));
        if out.get("create").is_some() { continue; } // the old state does not fit either
        let p = &out["patches"][0];
        if p["reply"]["ok"] == true { break; }
        let error = &p["reply"]["error"];
        if error["code"] != "E_MIGRATION_TRAP" { continue; }
        let fault = &error["details"]["fault"];
        assert_eq!(fault["trap"], "TRAP_OOM", "{fault}");
        assert_eq!(fault["function"], "derived migration of Arena<Cell>", "{fault}");
        let what = format!("Arena<Cell#{}> -> Arena<Cell>", &live.ir.types["Cell"].type_hash[..8]);
        assert_eq!(fault["expr"], what.as_str(), "{fault}");
        assert_eq!(p["state"]["result"]["value"], out["before"]["result"]["value"]);
        assert_eq!(p["old_digest_before"], p["old_digest_after"]);
        seen = true;
    }
    assert!(seen, "no quota separated the old state from the converted one");
}

// ----- annotated migration locals (ticket tk-4ad2a8) -------------------------------------------------

const MODES: &str = "\
enum Mode {
    Idle,
    Run,
}

struct S {
    mode: Mode,
    n: i64,
}

cell modes {
    state: S;
    caps: [];
}

fn modes.init() -> S {
    return S { mode: Mode::Run, n: 0 };
}

fn modes.step(inout s: S, dt: f64) -> void {
    s.n = s.n + 1;
}
";

/// The old `Mode` gains a variant: its layout key differs from the new `Mode`'s.
const MODES_CHANGED: &str = "\
patch modes base #{{ir_hash}} {
    enum Mode {
        Idle,
        Run,
        Halt,
    }

    struct S {
        mode: Mode,
        n: i64,
        runs: i64,
    }

    migrate S#{{type_hash:S}} -> S (old) {
        let m: Mode#{{h8:Mode}} = old.mode;
        let pair: [Mode#{{h8:Mode}}; 2] = [m; 2];
        let o: Option<Mode#{{h8:Mode}}> = Some(pair[1]);
        let mut runs: i64 = 0;
        match pair[0] {
            Mode#{{h8:Mode}}::Run => {
                runs = runs + 1;
            },
            _ => {
            },
        }
        match o {
            Some(x) => {
                match x {
                    Mode#{{h8:Mode}}::Run => {
                        runs = runs + 10;
                    },
                    _ => {
                    },
                }
            },
            None => {
            },
        }
        return S { mode: migrate(in m), runs: runs, ..old };
    }

    fn modes.init() -> S {
        return S { mode: Mode::Halt, n: 0, runs: 0 };
    }
}
";

/// `Mode` is unchanged: the old type named by the annotation is the new type.
const MODES_SHARED: &str = "\
patch modes base #{{ir_hash}} {
    struct S {
        mode: Mode,
        n: i64,
        runs: i64,
    }

    migrate S#{{type_hash:S}} -> S (old) {
        let m: Mode#{{h8:Mode}} = old.mode;
        let o: Option<Mode#{{h8:Mode}}> = Some(m);
        let mut runs: i64 = 0;
        match o {
            Some(x) => {
                match x {
                    Mode#{{h8:Mode}}::Run => {
                        runs = 7;
                    },
                    _ => {
                    },
                }
            },
            None => {
            },
        }
        return S { mode: m, runs: runs, ..old };
    }

    fn modes.init() -> S {
        return S { mode: Mode::Idle, n: 0, runs: 0 };
    }
}
";

/// Substitutes `{{h8:Name}}` with the eight-digit abbreviation of the base type's hash.
fn abbreviated(live: &Live, template: &str) -> String {
    let mut source = template.to_string();
    while let Some((_, rest)) = source.split_once("{{h8:") {
        let (name, _) = rest.split_once("}}").expect("unclosed abbreviated hash template");
        source = source.replace(&format!("{{{{h8:{name}}}}}"), &live.ir.types[name].type_hash[..8]);
    }
    source
}

#[test]
fn migration_locals_annotated_with_an_abbreviated_old_hash_build_and_run() {
    let live = live(MODES);
    let mode_hash = live.ir.types["Mode"].type_hash.clone();

    let built = patch(&live, &abbreviated(&live, MODES_CHANGED));
    let c = &built.report.generated.c_source;
    let old_mode = format!("zorn_o_Mode_{}", &mode_hash[..8]);
    assert!(c.contains(&format!("{old_mode} v_m")), "the local has the old C type\n{c}");
    for sanitize in [false, true] {
        let out = apply(&live, 3, &[(with_request(&built.params, json!({"probation_ticks": 1})), 0)], sanitize);
        let p = &out["patches"][0];
        assert_eq!(p["reply"]["ok"], true, "{p}");
        assert_eq!(p["state"]["result"]["value"], json!({"mode": "Run", "n": 4, "runs": 11}), "{p}");
        assert_eq!(p["old_digest_before"], p["old_digest_after"]);
    }

    let built = patch(&live, &abbreviated(&live, MODES_SHARED));
    let c = &built.report.generated.c_source;
    assert!(!c.contains("zorn_o_Mode_"), "an unchanged old type shares the new C type\n{c}");
    assert!(c.contains("zorn_t_Mode v_m"), "{c}");
    let out = apply(&live, 2, &[(with_request(&built.params, json!({"probation_ticks": 0})), 0)], true);
    let p = &out["patches"][0];
    assert_eq!(p["reply"]["ok"], true, "{p}");
    assert_eq!(p["state"]["result"]["value"], json!({"mode": "Run", "n": 2, "runs": 7}), "{p}");

    // A prefix that does not match the base type remains a verifier error.
    let wrong = if mode_hash.starts_with("deadbeef") { "deadbeee" } else { "deadbeef" };
    let source = live.template(&MODES_CHANGED.replace("let m: Mode#{{h8:Mode}}", &format!("let m: Mode#{wrong}")));
    let source = abbreviated(&live, &source);
    let outcome = live.verify(&source, &[]);
    assert!(outcome.diagnostics.iter().any(|d| d.code == "E_PATCH_HASH_MISMATCH"), "{:?}", outcome.diagnostics);
}

#[test]
fn nested_owned_sequences_migrate_and_clone_without_touching_the_old_state() {
    let live = live(r#"
        struct Entry { data: Bytes }
        struct State { entries: Seq<Seq<Entry>>, stable: Seq<Bytes> }
        cell queue { state: State; }
        fn queue.init() -> State {
            let mut entries: Seq<Seq<Entry>> = seq_new();
            let mut group: Seq<Entry> = seq_new();
            let mut data = bytes_new();
            bytes_push(inout data, 3u8);
            seq_push(inout group, Entry { data: move data });
            seq_push(inout entries, move group);
            let mut stable: Seq<Bytes> = seq_new();
            let mut label = bytes_new();
            bytes_push(inout label, 4u8);
            seq_push(inout stable, move label);
            return State { entries: move entries, stable: move stable };
        }
        fn queue.step(inout s: State, dt: f64) -> void {}
    "#);
    let built = patch(&live, r#"
        patch queue base #{{ir_hash}} {
            struct Entry { data: Bytes, tag: u64 }
            migrate Entry#{{type_hash:Entry}} -> Entry (old) {
                return Entry { tag: 7u64, ..old };
            }
            fn queue.init() -> State {
                return State { entries: seq_new(), stable: seq_new() };
            }
            fn queue.step(inout s: State, dt: f64) -> void {
                let mut group = seq_remove(inout s.entries, 0);
                let mut job = seq_remove(inout group, 0);
                bytes_set(inout job.data, 0, 5u8);
                seq_push(inout group, move job);
                seq_push(inout s.entries, move group);
                let mut label = seq_remove(inout s.stable, 0);
                bytes_set(inout label, 0, 6u8);
                seq_push(inout s.stable, move label);
            }
        }
    "#);
    let params = with_request(&built.params, json!({"probation_ticks": 1}));
    let out = apply(&live, 0, &[(params, 0)], false);
    let patched = &out["patches"][0];
    assert_eq!(patched["reply"]["ok"], true, "{patched}");
    assert_eq!(patched["state"]["result"]["value"], json!({
        "entries": [[{"data": {"len": 1, "hex": "05"}, "tag": 7}]],
        "stable": [{"len": 1, "hex": "06"}]
    }));
    assert_eq!(patched["old_digest_before"], patched["old_digest_after"]);
}

#[test]
fn callback_targets_follow_patch_generation() {
    let source = r#"
        struct State { n: i32 }
        cell app { state: State; caps: [native]; }
        fn transform(x: i32) -> i32 { return x + 1; }
        fn app.init() -> State { return State { n: 0 }; }
        fn app.step(inout s: State, dt: f64) -> void { }
    "#;
    let (ast, diagnostics) = zorn_syntax::parse_program(source, "test.zorn");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let ast = ast.unwrap();
    let platform = Platform::with_native(&ast).unwrap();
    let (mut ir, diagnostics) = zorn_ir::lower(ast);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let diagnostics = zorn_check::check_program(&mut ir, &platform, &Options { warnings: false });
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let fin = zorn_ir::finalize(&ir, None).unwrap();
    let ir = zorn_ir::parse(&fin.ir_json).unwrap();
    let base_dir = TempDir::new("callback-base");
    let opts = BuildOptions { cc: Some(cc().into()), opt: "-O2".into(), extra_cflags: vec![],
        stack: StackPolicy::Qualify, lineage: None };
    let base = zorn_codegen_c::build_bundle(&ir, &platform, base_dir.path(), &opts).unwrap();
    let source = format!("patch app base #{} {{ fn transform(x: i32) -> i32 {{ return x + 9; }} }}", fin.ir_hash);
    let (ast, diagnostics) = zorn_syntax::parse_program(&source, "patch.zorn");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let FileKind::Patch(decl) = ast.unwrap().kind else { panic!("expected patch") };
    let caps = vec!["native".to_string()];
    let outcome = verify_patch(&ir, &caps, &caps, &decl, &platform, &Options { warnings: false });
    assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
    let patch = PatchBuild::new(&ir, &outcome, &source).unwrap();
    let patch_dir = TempDir::new("callback-patch-bundle");
    let built = build_patch_bundle(&patch, &platform, patch_dir.path(), &opts).unwrap();
    let dir = TempDir::new("callback-patch");
    let source = dir.path().join("test.c");
    let exe = dir.path().join("test");
    std::fs::write(&source, r#"
#include "zorn_rt.h"
#include <assert.h>
#include <dlfcn.h>
#include <string.h>
static int32_t call(const char *path) {
    void *lib = dlopen(path, RTLD_NOW | RTLD_LOCAL);
    assert(lib);
    void *symbol = dlsym(lib, "zorn_cell_describe");
    const zorn_cell_descriptor_t *(*describe)(void);
    memcpy(&describe, &symbol, sizeof describe);
    assert(describe);
    const zorn_cell_descriptor_t *d = describe();
    const zorn_callback_target_t *target = NULL;
    for (uint32_t i = 0; i < d->callback_count; ++i)
        if (!strcmp(d->callbacks[i].name, "transform")) target = &d->callbacks[i];
    assert(target && !strcmp(target->sig, "fn(i32)->i32"));
    zorn_ctx_t ctx = {0};
    int32_t x = 5, result = 0;
    const void *args[] = { &x };
    target->invoke(&ctx, args, &result);
    dlclose(lib);
    return result;
}
int main(int argc, char **argv) {
    assert(argc == 3);
    assert(call(argv[1]) == 6);
    assert(call(argv[2]) == 14);
    return 0;
}
"#).unwrap();
    let output = std::process::Command::new(cc())
        .args(["-std=c17", "-O2", "-Wall", "-Wextra", "-Werror"])
        .arg("-I").arg(repo().join("runtime/include")).arg(&source).arg("-ldl").arg("-o").arg(&exe)
        .output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let output = std::process::Command::new(exe).arg(&base.binary).arg(&built.binary).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}
