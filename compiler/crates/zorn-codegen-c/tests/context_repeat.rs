//! Native `[e; _]` (DESIGN.md §10.3): shares the explicit repeat lowering, evaluates its element
//! once with its normal effects and traps, works in live units and user migrations, and an IR
//! whose recorded extent disagrees with its contextual destination never reaches native generation.

mod common;

use std::fs;
use std::process::Command;

use zorn_check::{Options, Platform, check_exec, verify_patch};
use zorn_codegen_c::{BuildOptions, PatchBuild, StackPolicy, build_patch_bundle, build_unit};
use zorn_ir::ProgramIr;
use zorn_syntax::FileKind;
use common::*;
use serde_json::{Value, json};

fn ticks(n: u64) -> Vec<String> { vec!["--ticks".into(), n.to_string()] }

const VALUES: &str = "
struct Grid { rows: [[u8; 3]; 2], one: [i32; 1], wide: [i64; 5], calls: u32, seen: [u32; 4], single: [u32; 1], zero: u32 }
cell g { state: Grid; caps: []; invariant: state.calls == 0u32 || state.seen[3usize] != 0u32; }
fn fill(v: i64) -> [i64; 5] { return [v; _]; }
fn sum(a: [i32; 1], b: [i32; 3]) -> i32 { return a[0usize] + b[0usize] + b[2usize]; }
fn bump(inout n: u32) -> u32 { n += 1u32; return n; }
fn g.init() -> Grid {
    let mut rows: [[u8; 3]; 2] = [[1; _]; _];
    rows[1usize] = [2; _];
    let total = sum([4; _], [-2; _]);
    return Grid { rows: rows, one: [total; _], wide: fill(-9), calls: 0u32, seen: [0; _], single: [0; _], zero: 0u32 };
}
fn g.step(inout s: Grid, _dt: f64) -> void {
    s.seen = [bump(inout s.calls); _];
    s.single = [bump(inout s.calls); _];
}
fn g.fail(inout s: Grid) -> void { s.seen = [100u32 / s.zero; _]; }
";

#[test]
fn values_effects_and_n_equals_one_on_every_compiler() {
    let ir = program(VALUES);
    for cc in compilers() {
        // ASan instruments the export table under clang; the sanitized run uses the first compiler.
        for sanitize in [false, true].into_iter().filter(|&s| !s || cc == compilers()[0]) {
            let dir = TempDir::new("context-repeat");
            let extra: &[&str] = if sanitize { SANITIZE } else { &[] };
            let bundle = build(&ir, dir.path(), cc, "-O2", extra).unwrap_or_else(|e| panic!("{cc}: {e}: {}", e.details));
            let run = run_cell(&bundle.binary, sanitize, &ticks(2));
            assert_eq!(run.code, Some(0), "{cc}: {}\n{}", run.json, run.stderr);
            assert_eq!(run.json["status"], "running", "{cc}: {}", run.json);
            // One evaluation per repeat: each step calls `bump` exactly twice, whatever the extent.
            assert_eq!(run.json["state"], json!({
                "rows": [[1, 1, 1], [2, 2, 2]], "one": [0], "wide": [-9, -9, -9, -9, -9],
                "calls": 4, "seen": [3, 3, 3, 3], "single": [4], "zero": 0,
            }), "{cc}");
        }
    }
}

#[test]
fn a_trapping_element_traps_once_before_any_element_is_stored() {
    let source = VALUES.replace("    s.single = [bump(inout s.calls); _];\n", "    s.single = [bump(inout s.calls); _];\n    if s.calls == 4u32 { g.fail(inout s); }\n");
    let ir = program(&source);
    let dir = TempDir::new("context-repeat-trap");
    let bundle = build(&ir, dir.path(), compilers()[0], "-O2", &[]).unwrap();
    let run = run_cell(&bundle.binary, false, &ticks(3));
    assert_eq!(run.json["status"], "parked", "{}", run.json);
    assert_eq!(run.json["trap"]["code"], "TRAP_DIV_ZERO");
    assert_eq!(run.json["trap"]["fn"], "g.fail");
    assert_eq!(run.json["trap"]["what"], "100u32 / s.zero");
    assert_eq!(run.json["state"]["seen"], json!([3, 3, 3, 3]), "{}", run.json);
}

#[test]
fn assigning_a_large_repeat_keeps_only_the_element_across_place_evaluation() {
    let ir = program("
struct S { rows: [[[u64; 1]; 32768]; 2], seed: [u64; 1], ends: [u64; 2] }
cell c { state: S; caps: []; }
fn choose(inout seed: [u64; 1]) -> usize { seed[0] += 1; return 1; }
fn c.init() -> S {
    return S { rows: [[[0; _]; _], [[0; _]; _]], seed: [7; _], ends: [0; _] };
}
fn c.step(inout s: S, dt: f64) -> void {
    s.rows[choose(inout s.seed)] = [s.seed; _];
    s.ends = [s.rows[1][0][0], s.rows[1][32767][0]];
}");
    let dir = TempDir::new("context-repeat-assignment");
    let bundle = build(&ir, dir.path(), compilers()[0], "-O0", &[]).unwrap_or_else(|e| panic!("{e}: {}", e.details));
    let run = run_cell(&bundle.binary, false, &ticks(1));
    assert_eq!(run.code, Some(0), "{}\n{}", run.json, run.stderr);
    assert_eq!(run.json["status"], "running", "{}", run.json);
    assert_eq!(run.json["state"]["seed"], json!([8]));
    assert_eq!(run.json["state"]["ends"], json!([7, 7]));
}

#[test]
fn contextual_and_explicit_spelling_share_the_lowering() {
    let contextual = program(VALUES);
    let explicit = program(&VALUES.replace("rows: [[u8; 3]; 2] = [[1; _]; _]", "rows: [[u8; 3]; 2] = [[1; 3]; 2]"));
    let (a, b) = (TempDir::new("ctx"), TempDir::new("exp"));
    let a = build(&contextual, a.path(), compilers()[0], "-O2", &[]).unwrap();
    let b = build(&explicit, b.path(), compilers()[0], "-O2", &[]).unwrap();
    assert_eq!(a.manifest.state_type_hash, b.manifest.state_type_hash);
    assert_ne!(a.manifest.ir_hash, b.manifest.ir_hash);
    let a_run = run_cell(&a.binary, false, &ticks(2));
    let b_run = run_cell(&b.binary, false, &ticks(2));
    assert_eq!(a_run.json["status"], "running");
    assert_eq!(b_run.json["status"], "running");
    assert_eq!(a_run.json["state"], b_run.json["state"]);
    assert!(a.generated.source.contains("[[1; _]; _]"), "source keeps the authored spelling");
}

// Inject an interrupt at the third repeat poll: one before the 4096-element fill,
// one before the first chunk of the 4097-element fill, and one before its tail.
const POLL_PROBE: &str = r#"
#include "zorn_rt.h"
#include <assert.h>
#include <stdlib.h>
#include <string.h>

static void observe_poll(zorn_ctx_t *ctx, uint32_t site)
{
    static unsigned repeat_polls;
    if (ctx->host && zorn_cell_describe()->trap_sites[site].what[0] == '[' && ++repeat_polls == 3)
        atomic_store_explicit(&ctx->poll, ZORN_POLL_INTERRUPT, memory_order_relaxed);
    zorn_safepoint(ctx, site);
}

#define zorn_safepoint observe_poll
#include "generated.c"
#undef zorn_safepoint

static void interrupt(zorn_ctx_t *ctx, uint32_t site)
{
    const zorn_cell_descriptor_t *d = zorn_cell_describe();
    assert(strcmp(d->trap_sites[site].what, "[bump(inout s.calls); 4097]") == 0);
    const zorn_field_desc_t *fields = d->types[d->state_type].fields;
    const unsigned char *state = ctx->host;
    for (size_t i = 0; i < 4096; ++i) {
        assert(state[fields[0].offset + i] == 1);
        assert(state[fields[1].offset + i] == 2);
    }
    assert(state[fields[1].offset + 4096] == 0);
    assert(state[fields[2].offset] == 2);
    free(ctx->host);
    exit(EXIT_SUCCESS);
}

int main(void)
{
    const zorn_cell_descriptor_t *d = zorn_cell_describe();
    const zorn_host_api_t api = { .safepoint = interrupt };
    zorn_ctx_t ctx = { .api = &api };
    void *state = malloc(d->types[d->state_type].size);
    assert(state);
    d->init(&ctx, state);
    ctx.host = state;
    d->step(&ctx, state, 0.0);
    free(state);
    return EXIT_FAILURE;
}
"#;

#[test]
fn repeats_poll_at_the_4096_element_boundary() {
    let ir = program("
struct S { short: [u8; 4096], long: [u8; 4097], calls: u8 }
cell c { state: S; caps: []; }
fn bump(inout calls: u8) -> u8 { calls += 1; return calls; }
fn c.init() -> S { return S { short: [0; _], long: [0; _], calls: 0 }; }
fn c.step(inout s: S, dt: f64) -> void {
    s.short = [bump(inout s.calls); _];
    s.long = [bump(inout s.calls); 4097];
}");
    let cc = compilers()[0];
    let dir = TempDir::new("context-repeat-poll");
    build(&ir, dir.path(), cc, "-O0", &[]).unwrap_or_else(|e| panic!("{e}: {}", e.details));
    fs::write(dir.path().join("probe.c"), POLL_PROBE).unwrap();
    let output = Command::new(cc).current_dir(dir.path())
        .args(["-std=c17", "-Wall", "-Wextra", "-Wpedantic", "-Werror", "probe.c", "-o", "probe"]).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let output = Command::new(dir.path().join("probe")).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn a_recorded_extent_that_disagrees_with_its_destination_is_refused() {
    let checked = program(VALUES);
    let fin = zorn_ir::finalize(&checked, None).unwrap();
    let text = String::from_utf8(fin.ir_json.clone()).unwrap();
    let node = r#"{"expr":"context_repeat","type":"[i64; 5]","value""#;
    assert_eq!(text.matches(node).count(), 1, "{text}");
    for wrong in ["[i64; 4]", "[i64; 6]"] {
        let tampered = text.replace(node, &node.replace("[i64; 5]", wrong));
        // Structurally valid: the element matches its child, so only the destination can refute it.
        let ir = zorn_ir::parse(tampered.as_bytes()).unwrap_or_else(|e| panic!("{wrong}: {e}"));
        let dir = TempDir::new("context-repeat-tampered");
        let e = build(&ir, dir.path(), compilers()[0], "-O2", &[]).unwrap_err();
        assert_eq!(e.code, "E_INTERNAL", "{wrong}: {e}");
        assert_eq!(e.details["recorded"], wrong, "{}", e.details);
        assert_eq!(e.details["checked"], "[i64; 5]");
        assert!(fs::read_dir(dir.path()).unwrap().next().is_none(), "{wrong}: something was generated");
    }
    // An inconsistent child slot is refused when the IR is decoded.
    let child = text.replacen(r#""value":{"kind":{"expr":"name","type":"i64","value":"v"}}"#,
        r#""value":{"kind":{"expr":"name","type":"i32","value":"v"}}"#, 1);
    assert_ne!(child, text);
    assert!(zorn_ir::parse(child.as_bytes()).is_err());
}

const QUEUE: &str = "
struct Queue { items: [u32; 4], head: usize, len: usize, next: u32 }
cell q { state: Queue; caps: []; invariant: state.len <= 4usize; }
fn q.init() -> Queue { return Queue { items: [0; _], head: 0usize, len: 0usize, next: 0u32 }; }
fn q.step(inout s: Queue, _dt: f64) -> void {
    s.next += 1u32;
    if s.len == 3usize { s.head = (s.head + 1usize) % 4usize; s.len -= 1usize; }
    s.items[(s.head + s.len) % 4usize] = s.next;
    s.len += 1usize;
}
";

const RESIZE: &str = "patch q base #{{ir_hash}} {
    struct Queue { items: [u32; 8], head: usize, len: usize, next: u32 }
    invariant: state.len <= 8usize;
    migrate Queue#{{type_hash:Queue}} -> Queue (old) {
        let mut next = Queue { items: [0; _], head: 0usize, ..old };
        for i in 0usize..old.len { next.items[i] = old.items[(old.head + i) % 4usize]; }
        return next;
    }
    fn q.init() -> Queue { return Queue { items: [0; _], head: 0usize, len: 0usize, next: 0u32 }; }
    fn q.step(inout s: Queue, _dt: f64) -> void {
        s.next += 1u32;
        if s.len == 7usize { s.head = (s.head + 1usize) % 8usize; s.len -= 1usize; }
        s.items[(s.head + s.len) % 8usize] = s.next;
        s.len += 1usize;
    }
}";

struct Live { ir: ProgramIr, hash: String, so: std::path::PathBuf, _dir: TempDir }

fn live(source: &str) -> Live {
    let fin = zorn_ir::finalize(&program(source), None).unwrap();
    let ir = zorn_ir::parse(&fin.ir_json).unwrap();
    let dir = TempDir::new("live");
    let report = build(&ir, dir.path(), compilers()[0], "-O2", &[]).unwrap();
    Live { ir, hash: fin.ir_hash, so: report.binary, _dir: dir }
}

#[test]
fn user_migration_resizes_a_wrapped_queue_through_the_host() {
    let live = live(QUEUE);
    let source = RESIZE.replace("{{ir_hash}}", &live.hash).replace("{{type_hash:Queue}}", &live.ir.types["Queue"].type_hash);
    let (ast, diagnostics) = zorn_syntax::parse_program(&source, "patch.zorn");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let FileKind::Patch(patch) = ast.unwrap().kind else { panic!("expected a patch") };
    let caps = zorn_ir::finalize(&live.ir, None).unwrap().manifest.caps;
    let outcome = verify_patch(&live.ir, &caps, &[], &patch, Platform::base(), &Options { warnings: false });
    assert!(outcome.diagnostics.iter().all(|d| d.severity != zorn_syntax::diag::Severity::Error), "{:?}", outcome.diagnostics);
    let dir = TempDir::new("patch");
    let build = PatchBuild::new(&live.ir, &outcome, &source).unwrap();
    let opts = BuildOptions { cc: Some(compilers()[0].into()), opt: "-O2".into(), extra_cflags: Vec::new(),
        stack: StackPolicy::Qualify, lineage: None };
    let report = build_patch_bundle(&build, Platform::base(), dir.path(), &opts).unwrap_or_else(|e| panic!("{e}: {}", e.details));
    assert_ne!(report.manifest.state_type_hash, live.ir.types["Queue"].type_hash);
    let params = json!({"so_path": report.binary, "ir_hash": report.manifest.ir_hash, "base_ir_hash": live.hash, "probation_ticks": 1});
    // Five ticks wrap the four-slot ring: logical contents 3, 4, 5 starting at slot 2.
    let args = vec!["--ticks".to_string(), "5".into(), "--patch".into(), params.to_string()];
    let run = run_cell(&live.so, false, &args);
    assert_eq!(run.code, Some(0), "{}\n{}", run.json, run.stderr);
    let out: &Value = &run.json;
    assert_eq!(out["before"]["result"]["value"], json!({"items": [5, 2, 3, 4], "head": 2, "len": 3, "next": 5}), "{out}");
    let p = &out["patches"][0];
    assert_eq!(p["reply"]["ok"], true, "{p}");
    assert_eq!(p["reply"]["result"]["migrated"], true);
    // Migrated in order into the new extent, then one probation tick of the new code.
    assert_eq!(p["state"]["result"]["value"], json!({"items": [3, 4, 5, 6, 0, 0, 0, 0], "head": 0, "len": 4, "next": 6}), "{p}");
    assert_eq!(p["old_digest_before"], p["old_digest_after"], "the old state was written");
}

const PROBE: &str = r#"
#include "zorn_rt.h"
#include <assert.h>
#include <string.h>

int main(void)
{
    const zorn_unit_descriptor_t *unit = zorn_unit_describe();
    assert(unit->kind == ZORN_UNIT_EXEC && unit->run_exec);
    _Alignas(8) unsigned char state[40] = {0};
    const uint32_t items[4] = {6, 1, 2, 3};
    memcpy(state, items, sizeof items);
    zorn_ctx_t ctx = {0};
    unit->run_exec(&ctx, state, NULL);
    uint32_t after[4];
    memcpy(after, state, sizeof after);
    for (int i = 0; i < 4; i++) assert(after[i] == 7);
    return 0;
}
"#;

#[test]
fn exec_unit_builds_and_runs_a_contextual_repeat() {
    let live = zorn_ir::parse(&zorn_ir::emit(&program(QUEUE)).unwrap()).unwrap();
    assert_eq!(live.types["Queue"].size, 40);
    let unit = check_exec(&live, "state.items = [state.items[0usize] + 1u32; _];", None).unwrap_or_else(|d| panic!("{d:?}"));
    for cc in compilers() {
        let dir = TempDir::new(cc);
        let opts = BuildOptions { cc: Some(cc.into()), ..BuildOptions::default() };
        let built = build_unit(&live, &unit, Platform::base(), dir.path(), &opts).unwrap_or_else(|e| panic!("{cc}: {e}: {}", e.details));
        assert_eq!(built.cc_output, "", "{cc} emitted diagnostics");
        let probe_c = dir.path().join("probe.c");
        let probe = dir.path().join("probe");
        fs::write(&probe_c, PROBE).unwrap();
        let output = Command::new(cc).args(["-std=c17", "-Wall", "-Wextra", "-Wpedantic", "-Werror", "-I"])
            .arg(repo().join("runtime/include")).arg(&probe_c).arg(&built.so_path).arg("-o").arg(&probe).output().unwrap();
        assert!(output.status.success(), "{cc}: {}", String::from_utf8_lossy(&output.stderr));
        let output = Command::new(&probe).env("LD_BIND_NOW", "1").output().unwrap();
        assert!(output.status.success(), "{cc}: {}", String::from_utf8_lossy(&output.stderr));
    }
}
