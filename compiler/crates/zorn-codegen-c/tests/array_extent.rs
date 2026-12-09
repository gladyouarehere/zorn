//! Fixed-array extents `p.len` executed (DESIGN.md §10.3, ticket tk-a72367): the generated code
//! resolves the array place once, with its index effects, bounds and handle checks, and never
//! copies or scans the array. Programs run under the mini host; migrations and rollback run
//! through the real in-process host; eval and exec units run through their descriptors.

mod common;

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use zorn_check::{Options, PatchOutcome, Platform, check_eval, check_exec, verify_patch};
use zorn_codegen_c::{BuildOptions, CodegenError, PatchBuild, StackPolicy, build_patch_bundle, build_unit};
use zorn_ir::ProgramIr;
use zorn_syntax::FileKind;
use common::*;
use serde_json::{Value, json};

fn cc() -> &'static str { compilers().first().copied().expect("gcc or clang") }

const GRID: &str = "\
struct Row { cells: [u8; 3] }
struct Real { len: u32, items: [u16; 5] }
struct State {
    cube: [[[u8; 4]; 3]; 2],
    rows: [Arena<u32>; 2],
    pool: Arena<Row>,
    slot: Handle<Row>,
    real: Real,
    log: u64,
    out: [usize; 6],
    ticks: u32,
}
cell grid {
    state: State;
    caps: [];
    invariant: state.out.len == 6;
    invariant: state.real.items.len > cast<usize>(state.real.len);
}
fn pick(inout log: u64, tag: u64, v: usize) -> usize {
    log = log * 10 + tag;
    return v;
}
fn width(in n: usize) -> usize { return n; }
fn grid.init() -> State {
    let mut pool: Arena<Row> = arena_new();
    let slot = arena_alloc(inout pool, Row { cells: [0u8; 3] });
    let mut rows: [Arena<u32>; 2] = [arena_new(), arena_new()];
    arena_alloc(inout rows[1], 7u32);
    return State {
        cube: [[[0u8; 4]; 3]; 2], rows: move rows, pool: move pool, slot: slot,
        real: Real { len: 2, items: [0u16; 5] }, log: 0, out: [0usize; 6], ticks: 0,
    };
}
fn grid.step(inout s: State, dt: f64) -> void {
    s.ticks += 1;
    s.log = 0;
    {{probe}}
    s.out[0] = s.cube.len;
    s.out[1] = s.cube[pick(inout s.log, 1, 1)][pick(inout s.log, 2, 2)].len;
    s.out[2] = s.rows.len + arena_len(in s.rows[1]);
    s.out[3] = s.pool[s.slot].cells.len;
    s.real.len = cast<u32>(s.ticks);
    s.out[4] = cast<usize>(s.real.len) + s.real.items.len;
    let mut total = width(in s.cube.len);
    for i in 0..s.cube.len {
        for j in 0..s.cube[i].len { total += s.cube[i][j].len; }
    }
    s.out[5] = total;
}
";

fn grid(probe: &str) -> ProgramIr { program(&GRID.replace("{{probe}}", probe)) }

fn run(ir: &ProgramIr, cc: &str, opt: &str, sanitize: bool, ticks: u32) -> (Value, String) {
    let dir = TempDir::new("extent");
    let extra: &[&str] = if sanitize { SANITIZE } else { &[] };
    let r = build(ir, dir.path(), cc, opt, extra).unwrap_or_else(|e| panic!("{cc} {opt}: {e}\n{}", e.details));
    assert_eq!(r.cc_output, "", "{cc} {opt}: the C compiler emitted diagnostics");
    let run = run_cell(&r.binary, sanitize, &["--ticks".into(), ticks.to_string()]);
    assert_eq!(run.code, Some(0), "{cc} {opt}: {}\n{}", run.json, run.stderr);
    (run.json, r.generated.source.clone())
}

#[test]
fn extents_of_nested_owned_arena_and_struct_places_execute_on_every_compiler() {
    let ir = grid("");
    for cc in compilers() {
        for (opt, sanitize) in [("-O0", false), ("-O2", false), ("-O1", true)] {
            // Sanitized bundles are qualified on the first compiler only, as elsewhere.
            if sanitize && cc != self::cc() { continue; }
            let (j, _) = run(&ir, cc, opt, sanitize, 3);
            assert_eq!(j["status"], "running", "{cc} {opt}: {j}");
            let state = &j["state"];
            assert_eq!(state["ticks"], 3);
            // cube.len, the 4-element innermost extent, 2 owned arenas + 1 element, a 3-cell row in
            // an arena slot, the u32 field `len` (= ticks) plus the extent 5, and 2 + 2*3*4.
            assert_eq!(state["out"], json!([2, 4, 3, 3, 8, 26]), "{cc} {opt}: {state}");
            // Both index expressions ran once each, left to right.
            assert_eq!(state["log"], 12, "{cc} {opt}");
            assert_eq!(state["real"]["len"], 3);
            // Nothing was copied out: the state, one block per arena buffer in use, no temporaries.
            assert_eq!(j["domain_blocks"], 5, "{cc} {opt}: {j}");
        }
    }
}

/// One trapping probe: the trap, its source text, and the state the trap left behind.
fn trap(probe: &str, code: &str, what: &str) -> Value {
    let ir = grid(probe);
    let mut last = Value::Null;
    for (opt, sanitize) in [("-O2", false), ("-O1", true)] {
        let (j, source) = run(&ir, cc(), opt, sanitize, 2);
        assert_eq!(j["status"], "parked", "{opt}: {j}");
        assert_eq!(j["trap"]["code"], code, "{opt}: {j}");
        assert_eq!(j["trap"]["fn"], "grid.step");
        assert_eq!(j["trap"]["what"], what, "{opt}: {j}");
        let at = source.find(what).unwrap();
        let line = source[..at].matches('\n').count() as u64 + 1;
        assert_eq!(j["trap"]["line"], line, "{opt}: {j}");
        last = j["state"].clone();
    }
    last
}

#[test]
fn adjacent_array_reads_observe_the_last_store_and_preserve_the_trapping_prefix() {
    let update = grid("
        s.real.items[1] = 3;
        for k in 2usize..5usize {
            s.real.items[k] = s.real.items[k - 1] + 2;
        }
        assert s.real.items[4] == 9;
        for k in 1usize..5usize {
            s.real.items[k - 1] = 12;
            s.real.items[k] = s.real.items[k - 1] + 1;
        }
    ");
    let overflow = grid("s.real.items[1] = 65534;
        for k in 2usize..5usize { s.real.items[k] = s.real.items[k - 1] + 1; }");
    for cc in compilers() {
        let (j, _) = run(&update, cc, "-O2", false, 1);
        assert_eq!(j["state"]["real"]["items"], json!([12,12,12,12,13]), "{cc}: {j}");
        let (j, _) = run(&overflow, cc, "-O2", false, 1);
        assert_eq!(j["trap"]["code"], "TRAP_INT_OVERFLOW", "{cc}: {j}");
        assert_eq!(j["trap"]["what"], "s.real.items[k - 1] + 1");
        assert_eq!(j["state"]["real"]["items"], json!([0,65534,65535,0,0]));
    }
}

#[test]
fn masked_indices_preserve_bounds_and_effects() {
    let (j, _) = run(&grid("
        let k = cast<usize>(cast<u64>(pick(inout s.log, 3, 7)) & 3);
        s.cube[0][0][k] = 17;
        s.real.items[pick(inout s.log, 4, 7) & 4] = 19;
        assert s.log == 34;
    "), cc(), "-O2", false, 1);
    assert_eq!(j["state"]["cube"][0][0][3], 17, "{j}");
    assert_eq!(j["state"]["real"]["items"][4], 19, "{j}");
    for (probe, what) in [
        ("let k = pick(inout s.log, 1, 5) & 5; s.real.items[k] = 1;", "s.real.items[k]"),
        ("let mut k = pick(inout s.log, 1, 7) & 3; k = 5; s.real.items[k] = 1;", "s.real.items[k]"),
        ("let mask = pick(inout s.log, 1, 5); s.real.items[7 & mask] = 1;", "s.real.items[7 & mask]"),
        ("let k = cast<usize>(s.real.items[pick(inout s.log, 1, 5)] & 3); s.real.items[k] = 1;",
            "s.real.items[pick(inout s.log, 1, 5)]"),
    ] {
        assert_eq!(trap(probe, "TRAP_INDEX_OOB", what)["log"], 1);
    }
}

#[test]
fn a_computed_out_of_bounds_index_traps_after_both_index_effects() {
    // The outer index is valid, the inner one is not: both picks run before the bounds checks.
    let state = trap("s.out[0] = s.cube[pick(inout s.log, 1, 1)][pick(inout s.log, 2, 3)].len;",
        "TRAP_INDEX_OOB", "s.cube[pick(inout s.log, 1, 1)][pick(inout s.log, 2, 3)]");
    assert_eq!(state["log"], 12, "{state}");
    assert_eq!(state["ticks"], 1, "{state}");
    assert_eq!(state["out"], json!([0, 0, 0, 0, 0, 0]), "the store never happened");

    // A known inner extent does not excuse an invalid outer index (the trap is the outer one).
    let state = trap("let k = cast<usize>(s.ticks) + 1;\n    s.out[0] = s.cube[k][0].len;", "TRAP_INDEX_OOB", "s.cube[k]");
    assert_eq!(state["ticks"], 1);
}

#[test]
fn a_stale_handle_traps_even_though_the_row_extent_is_known() {
    let state = trap("arena_free(inout s.pool, s.slot);\n    s.out[3] = s.pool[s.slot].cells.len;", "TRAP_STALE_HANDLE", "s.pool[s.slot]");
    assert_eq!(state["out"][3], 0);
}

#[test]
fn a_discarded_extent_read_still_checks_its_place() {
    let state = trap("let k = cast<usize>(s.ticks) + 1;\n    width(in s.cube[k].len);", "TRAP_INDEX_OOB", "s.cube[k]");
    assert_eq!(state["log"], 0);
}

#[test]
fn reading_the_extent_of_a_large_array_allocates_no_array_temporary() {
    let src = "\
struct State { big: [u64; 16384], n: usize }
cell big { state: State; caps: []; invariant: state.n <= state.big.len; }
fn width(in n: usize) -> usize { return n; }
fn count(in s: State) -> usize { return s.big.len + width(in s.big.len); }
fn big.init() -> State { return State { big: [0u64; 16384], n: 0 }; }
fn big.step(inout s: State, dt: f64) -> void {
    s.n = count(in s) / 2;
    s.big[s.big.len - 1] = cast<u64>(s.big.len);
}
";
    // A 128 KiB copy would exceed the 64 KiB source frame bound (E_FRAME_TOO_LARGE) and the
    // native stack qualification of the build.
    let ir = program(src);
    let dir = TempDir::new("big");
    let r = build(&ir, dir.path(), cc(), "-O0", &[]).unwrap_or_else(|e| panic!("{e}\n{}", e.details));
    let stack = r.stack.as_ref().expect("a qualified build");
    for frame in stack.checked.iter().chain(&stack.unchecked) {
        assert!(frame.frame < 4096, "{} uses {} bytes", frame.function, frame.frame);
    }
    let run = run_cell(&r.binary, false, &["--ticks".into(), "1".into()]);
    assert_eq!(run.json["status"], "running", "{}", run.json);
    assert_eq!(run.json["state"]["n"], 16384);
    assert_eq!(run.json["state"]["big"][16383], 16384);
}

// ----- live units ----------------------------------------------------------------------------------

const QUEUE: &str = "\
struct Queue { items: [u64; 4], head: usize, len: usize, next: u64 }
cell q {
    state: Queue;
    caps: [];
    invariant: state.head < state.items.len;
    invariant: state.len <= state.items.len;
}
fn q.init() -> Queue { return Queue { items: [0u64; 4], head: 0, len: 0, next: 1 }; }
fn q.step(inout s: Queue, dt: f64) -> void {
    if s.len == s.items.len {
        s.head = (s.head + 1) % s.items.len;
        s.len -= 1;
    }
    s.items[(s.head + s.len) % s.items.len] = s.next;
    s.len += 1;
    s.next += 1;
}
";

const UNIT_PROBE: &str = r#"
#include "zorn_rt.h"
#include <stdint.h>
#include <stdio.h>
#include <string.h>

struct queue { uint64_t items[4]; uint64_t head, len, next; };

int main(int argc, char **argv)
{
    const zorn_unit_descriptor_t *unit = zorn_unit_describe();
    if (argc != 2 || unit->abi_version != ZORN_RT_ABI_VERSION) return 2;
    zorn_ctx_t ctx = {0};
    struct queue state = {{5, 6, 3, 4}, 2, 4, 7};
    if (strcmp(argv[1], "eval") == 0) {
        uint64_t result = 0;
        unit->run_eval(&ctx, &state, &result);
        printf("{\"result\":%llu}\n", (unsigned long long)result);
    } else {
        unit->run_exec(&ctx, &state, NULL);
        printf("{\"items\":[%llu,%llu,%llu,%llu],\"head\":%llu,\"len\":%llu}\n",
               (unsigned long long)state.items[0], (unsigned long long)state.items[1],
               (unsigned long long)state.items[2], (unsigned long long)state.items[3],
               (unsigned long long)state.head, (unsigned long long)state.len);
    }
    return 0;
}
"#;

#[test]
fn eval_and_exec_units_read_the_extent_of_the_live_state() {
    let live = zorn_ir::parse(&zorn_ir::emit(&program(QUEUE)).unwrap()).unwrap();
    let eval = check_eval(&live, "cast<u64>(state.items.len) * 10 + state.items[(state.head + state.len - 1) % state.items.len]").unwrap();
    let exec = check_exec(&live,
        "state.items[state.items.len - 1] = cast<u64>(state.items.len) * 100;\nstate.head = state.items.len - 1;\nstate.len = 1;", None).unwrap();
    for cc in compilers() {
        let dir = TempDir::new("units");
        let probe_c = dir.path().join("probe.c");
        fs::write(&probe_c, UNIT_PROBE).unwrap();
        for (kind, unit, expected) in [
            ("eval", &eval, json!({"result": 46})),
            ("exec", &exec, json!({"items": [5, 6, 3, 400], "head": 3, "len": 1})),
        ] {
            let opts = BuildOptions { cc: Some(cc.into()), ..BuildOptions::default() };
            let built = build_unit(&live, unit, Platform::base(), dir.path(), &opts).unwrap_or_else(|e| panic!("{cc} {kind}: {e}: {}", e.details));
            assert_eq!(built.cc_output, "", "{cc} {kind} emitted diagnostics");
            let probe = dir.path().join(format!("probe-{kind}"));
            let out = Command::new(cc).args(["-std=c17", "-Wall", "-Wextra", "-Wpedantic", "-Werror", "-I"])
                .arg(repo().join("runtime/include")).arg(&probe_c).arg(&built.so_path).arg("-o").arg(&probe).output().unwrap();
            assert!(out.status.success(), "{cc} {kind}: {}", String::from_utf8_lossy(&out.stderr));
            let out = Command::new(&probe).arg(kind).env("LD_BIND_NOW", "1").output().unwrap();
            assert!(out.status.success(), "{cc} {kind}: {}", String::from_utf8_lossy(&out.stderr));
            let got: Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(got, expected, "{cc} {kind}");
        }
    }
}

// ----- migration -----------------------------------------------------------------------------------

struct Live {
    ir: ProgramIr,
    hash: String,
    so: PathBuf,
    _dir: TempDir,
}

impl Live {
    fn new(source: &str) -> Live {
        let fin = zorn_ir::finalize(&program(source), None).unwrap();
        let ir = zorn_ir::parse(&fin.ir_json).unwrap();
        let dir = TempDir::new("live");
        let report = build(&ir, dir.path(), cc(), "-O2", &[]).unwrap_or_else(|e| panic!("base build: {e}\n{}", e.details));
        Live { ir, hash: fin.ir_hash, so: report.binary, _dir: dir }
    }

    fn patch(&self, template: &str, sanitize: bool) -> (Value, TempDir, String) {
        let source = template.replace("{{ir_hash}}", &self.hash).replace("{{type_hash:Queue}}", &self.ir.types["Queue"].type_hash);
        let (ast, diags) = zorn_syntax::parse_program(&source, "patch.zorn");
        assert!(diags.is_empty(), "parse: {diags:?}");
        let FileKind::Patch(p) = ast.unwrap().kind else { panic!("expected a patch") };
        let caps = zorn_ir::finalize(&self.ir, None).unwrap().manifest.caps;
        let outcome: PatchOutcome = verify_patch(&self.ir, &caps, &[], &p, Platform::base(), &Options { warnings: false });
        let errors: Vec<_> = outcome.diagnostics.iter().filter(|d| d.severity == zorn_syntax::diag::Severity::Error).collect();
        assert!(errors.is_empty(), "verify: {errors:?}");
        let dir = TempDir::new("patch");
        let build = || -> Result<_, CodegenError> {
            let patch = PatchBuild::new(&self.ir, &outcome, &source)?;
            let extra: Vec<String> = if sanitize { SANITIZE.iter().map(|s| s.to_string()).collect() } else { Vec::new() };
            let opts = BuildOptions { cc: Some(cc().into()), opt: "-O2".into(), stack: if sanitize { StackPolicy::Unqualified } else { StackPolicy::Qualify },
                extra_cflags: extra, lineage: None };
            build_patch_bundle(&patch, Platform::base(), dir.path(), &opts)
        };
        let report = build().unwrap_or_else(|e| panic!("patch build: {e}\n{}", e.details));
        assert_eq!(report.cc_output, "", "the C compiler emitted diagnostics");
        let params = json!({"so_path": report.binary, "ir_hash": report.manifest.ir_hash, "base_ir_hash": self.hash, "probation_ticks": 1});
        (params, dir, report.generated.c_source.clone())
    }
}

const GROW: &str = "\
patch q base #{{ir_hash}} {
    struct Queue { items: [u64; 8], head: usize, len: usize, next: u64 }
    migrate Queue#{{type_hash:Queue}} -> Queue (old) {
        let mut next = Queue { items: [0u64; _], head: 0usize, ..old };
        for i in 0..old.len {
            next.items[i] = old.items[(old.head + i) % old.items.len];
        }
        assert next.items.len == 2 * old.items.len;
        // `in p.len` borrows a scalar temporary, so migrating it is the usize identity.
        let old_extent: usize = migrate(in old.items.len);
        assert old_extent == 4;
        return next;
    }
    fn q.init() -> Queue { return Queue { items: [0u64; 8], head: 0, len: 0, next: 1 }; }
}
";

#[test]
fn a_four_to_eight_migration_reads_the_old_extent_and_a_trap_rolls_back() {
    let live = Live::new(QUEUE);
    // Reading one past the old extent traps inside the migration: the patch is rejected.
    let bad = GROW.replace("old.items[(old.head + i) % old.items.len]", "old.items[old.head + i]");
    for sanitize in [false, true] {
        let (bad_params, _bad_dir, _) = live.patch(&bad, sanitize);
        let (good_params, _good_dir, c) = live.patch(GROW, sanitize);
        // The extent is a constant of the old layout: no loop scans the old array for it.
        assert!(c.contains("_Static_assert(sizeof(zorn_o_Queue_"), "old layout proof missing");
        let mut args = vec!["--ticks".to_string(), "6".into()];
        // The failed patch is followed at once by the good one, so both see the wrapped queue.
        args.extend(["--patch".into(), bad_params.to_string()]);
        args.extend(["--patch".into(), good_params.to_string(), "--after".into(), "2".into()]);
        let run = run_cell(&live.so, sanitize, &args);
        assert_eq!(run.code, Some(0), "{}\n{}", run.json, run.stderr);
        let out = run.json;
        // Six pushes into four slots: wrapped, full, oldest first at head 2.
        let before = json!({"items": [5, 6, 3, 4], "head": 2, "len": 4, "next": 7});
        assert_eq!(out["before"]["result"]["value"], before, "{out}");

        let failed = &out["patches"][0];
        let error = &failed["reply"]["error"];
        assert_eq!(error["code"], "E_MIGRATION_TRAP", "{failed}");
        assert_eq!(error["details"]["fault"]["trap"], "TRAP_INDEX_OOB", "{failed}");
        assert_eq!(error["details"]["fault"]["phase"], "migrate");
        assert_eq!(error["details"]["fault"]["expr"], "old.items[old.head + i]");
        assert_eq!(failed["state"]["result"]["value"], before);
        assert_eq!(failed["old_digest_before"], failed["old_digest_after"], "the old state was written");
        assert_eq!(failed["old_state_is_live"], true);

        let good = &out["patches"][1];
        assert_eq!(good["reply"]["ok"], true, "{good}");
        assert_eq!(good["reply"]["result"]["migrated"], true);
        assert_eq!(good["old_digest_before"], good["old_digest_after"], "the old state was written");
        // Unwrapped oldest first through the old modulus; one probation tick appended 7 into the
        // new capacity instead of evicting, and two later ticks 8 and 9.
        assert_eq!(good["state"]["result"]["value"],
            json!({"items": [3, 4, 5, 6, 7, 0, 0, 0], "head": 0, "len": 5, "next": 8}), "{good}");
        assert_eq!(good["state_later"]["result"]["value"],
            json!({"items": [3, 4, 5, 6, 7, 8, 9, 0], "head": 0, "len": 7, "next": 10}), "{good}");
    }
}
