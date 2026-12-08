mod common;

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use zorn_check::{Options, Platform, check_eval, check_exec, verify_patch};
use zorn_codegen_c::{
    BuildOptions, FrameBound, PatchBuild, RT_HEADER, StackReport, build_patch_bundle,
    build_unit, generate_patch, generate_unit, qualify_stack, read_stack_usage,
};
use zorn_syntax::FileKind;
use common::{TempDir, build, program};

const F: u64 = 256 * 1024;
const CHECKED_OVERHEAD: u64 = 8 + 8 + 128; // Return address, saved frame pointer, red zone.
const UNCHECKED_OVERHEAD: u64 = 16; // Return address and alignment at an unchecked call.

fn checked<'a>(stack: &'a StackReport, name: &str) -> &'a FrameBound {
    stack.checked.iter().find(|f| f.function == name)
        .unwrap_or_else(|| panic!("missing {name} in {stack:?}"))
}

const BOUNDARY_C: &str = r#"
#include <stddef.h>
#include <stdint.h>

__attribute__((noinline))
static unsigned int scratch(size_t i, unsigned char byte)
{
    _Alignas(16) volatile unsigned char bytes[FRAME_BYTES];
    if (i >= sizeof bytes) return 0;
    bytes[i] = byte;
    return bytes[i];
}

unsigned int entry(uintptr_t limit, size_t i, unsigned char byte)
{
    if ((uintptr_t)__builtin_frame_address(0) < limit) return 0;
    return scratch(i, byte) + 1u;
}
"#;

const FRAME_FLAGS: &[&str] = &[
    "-fstack-usage", "-mno-red-zone", "-fno-stack-protector", "-fno-omit-frame-pointer",
    "-mno-omit-leaf-frame-pointer",
];

fn compile(command: &mut Command) {
    let out = command.output().unwrap();
    assert!(out.status.success(), "{command:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn sized_object(dir: &TempDir, cc: &str, opt: &str, source: &str, bytes: u64) -> PathBuf {
    fs::write(dir.path().join("object.c"), source).unwrap();
    compile(Command::new(cc)
        .args(["-std=c17", opt, "-fPIC", "-shared", "-fvisibility=hidden"])
        .args(FRAME_FLAGS)
        .arg(format!("-DFRAME_BYTES={bytes}"))
        .args(["object.c", "-o", "object.so"])
        .current_dir(dir.path()));
    dir.path().join("object.so")
}

#[test]
fn final_object_limit_is_inclusive() {
    for cc in ["gcc", "clang"] {
        // GCC and Clang report different fixed frame costs. Measure those independently of the
        // qualifier, then change the real buffer size by whole ABI alignment slots.
        let baseline = TempDir::new("stack-baseline");
        let bytes = 64 * 1024;
        sized_object(&baseline, cc, "-O2", BOUNDARY_C, bytes);
        let frames = read_stack_usage(baseline.path(), cc).unwrap();
        let frame = |name| frames.iter().find(|(n, _)| n == name).unwrap().1;
        let exact_bytes = bytes + F - (frame("entry") + frame("scratch") + CHECKED_OVERHEAD + UNCHECKED_OVERHEAD);
        assert_eq!(exact_bytes % 16, 0, "{cc}: {frames:?}");
        let roots = ["entry".into()];

        let exact = TempDir::new("stack-at-limit");
        let object = sized_object(&exact, cc, "-O2", BOUNDARY_C, exact_bytes);
        let stack = qualify_stack(exact.path(), &object, &roots, cc)
            .unwrap_or_else(|e| panic!("{cc}: {e}: {}", e.details));
        assert_eq!(stack.limit, F, "{cc}");
        assert_eq!(stack.max_bound, F, "{cc}: {stack:?}");
        assert_eq!(checked(&stack, "entry").bound, F, "{cc}: {stack:?}");

        let above = TempDir::new("stack-above-limit");
        let object = sized_object(&above, cc, "-O2", BOUNDARY_C, exact_bytes + 16);
        let err = qualify_stack(above.path(), &object, &roots, cc).unwrap_err();
        assert_eq!(err.code, "E_CC_FAILED", "{cc}: {err}");
        assert_eq!(err.details["function"], "entry", "{cc}: {err}");
        assert_eq!(err.details["limit"], F, "{cc}: {err}");
        assert_eq!(err.details["bound"], F + 16, "{cc}: {err}");
    }
}

const DISTANCE_PROBE: &str = r#"
#include <stdint.h>

__attribute__((noinline))
uintptr_t sample_next(uintptr_t limit)
{
    uintptr_t frame = (uintptr_t)__builtin_frame_address(0);
    return frame < limit ? 0 : frame;
}

__attribute__((noinline))
void sample_unchecked(uintptr_t samples[2])
{
    _Alignas(16) volatile unsigned char bytes[65536];
    bytes[0] = 1;
    samples[1] = (uintptr_t)&bytes[0];
}

void sample_access(uintptr_t limit, uintptr_t samples[2])
{
    uintptr_t frame = (uintptr_t)__builtin_frame_address(0);
    if (frame < limit) return;
    samples[0] = frame;
    sample_unchecked(samples);
}

void sample_transition(uintptr_t limit, uintptr_t samples[2])
{
    uintptr_t frame = (uintptr_t)__builtin_frame_address(0);
    _Alignas(16) volatile unsigned char bytes[65536];
    if (frame < limit || limit >= sizeof bytes) return;
    bytes[limit] = 1;
    samples[0] = frame;
    samples[1] = sample_next(limit);
    (void)bytes[limit];
}
"#;

const DISTANCE_DRIVER: &str = r#"
#include <inttypes.h>
#include <stdio.h>

void sample_access(uintptr_t limit, uintptr_t samples[2]);
void sample_transition(uintptr_t limit, uintptr_t samples[2]);

int main(void)
{
    uintptr_t access[2] = {0}, transition[2] = {0};
    sample_access(1, access);
    sample_transition(1, transition);
    printf("%" PRIuPTR " %" PRIuPTR " %" PRIuPTR " %" PRIuPTR "\n",
           access[0], access[1], transition[0], transition[1]);
    return 0;
}
"#;

#[test]
fn object_bounds_lowest_access_and_next_checked_frame_separately() {
    let roots = ["sample_access".into(), "sample_transition".into(), "sample_next".into()];
    for cc in ["gcc", "clang"] {
        let dir = TempDir::new("stack-distances");
        fs::write(dir.path().join("probe.c"), DISTANCE_PROBE).unwrap();
        fs::write(dir.path().join("driver.c"), DISTANCE_DRIVER).unwrap();
        compile(Command::new(cc)
            .args(["-std=c17", "-O2", "-fPIE", "-fno-optimize-sibling-calls"])
            .args(FRAME_FLAGS)
            .args(["-c", "probe.c", "-o", "probe.o"])
            .current_dir(dir.path()));
        compile(Command::new(cc)
            .args(["-std=c17", "-pie", "driver.c", "probe.o", "-o", "probe"])
            .current_dir(dir.path()));
        let object = dir.path().join("probe");
        let stack = qualify_stack(dir.path(), &object, &roots, cc)
            .unwrap_or_else(|e| panic!("{cc}: {e}: {}", e.details));
        let out = Command::new(&object).output().unwrap();
        assert!(out.status.success(), "{cc}: {}", String::from_utf8_lossy(&out.stderr));
        let addresses: Vec<u64> = std::str::from_utf8(&out.stdout).unwrap().split_whitespace()
            .map(|s| s.parse().unwrap()).collect();
        let [access_frame, byte, caller_frame, next_frame] = addresses[..]
            else { panic!("{cc}: {addresses:?}") };

        // Separate paths: an unchecked leaf's deepest byte versus a checked callee's frame.
        // Neither endpoint comes from the qualifier or its ABI allowances.
        assert!(0 < byte && byte < access_frame, "{cc}: {addresses:?}");
        let lowest_access = access_frame - byte;
        let access_bound = checked(&stack, "sample_access").bound;
        assert!((65536..=access_bound).contains(&lowest_access), "{cc}: access {lowest_access}, bound {access_bound}");

        assert!(0 < next_frame && next_frame < caller_frame, "{cc}: {addresses:?}");
        let next_checked_frame = caller_frame - next_frame;
        let transition_bound = checked(&stack, "sample_transition").bound;
        assert!((65536..=transition_bound).contains(&next_checked_frame), "{cc}: next check {next_checked_frame}, bound {transition_bound}");
        assert!(stack.max_bound <= F, "{cc}: {stack:?}");
    }
}

const AGGREGATES: &str = "\
struct Packet { bytes: [u8; 32768] }
struct State { at: usize, total: u8, cold: [u8; 262144] }
cell c { state: State; caps: []; }
fn c.init() -> State { return State { at: 1, total: 7, cold: [0; 262144] }; }
fn pack(byte: u8) -> Packet { return Packet { bytes: [byte; 32768] }; }
fn consume(p: Packet, at: usize, a: u64, b: u64, c0: u64, d: u64, e: u64, f: u64, g: u64, h: u64) -> u8 {
    return p.bytes[at] ^ truncate<u8>(a ^ b ^ c0 ^ d ^ e ^ f ^ g ^ h);
}
fn c.step(inout s: State, dt: f64) -> void {
    let packet = pack(s.total);
    s.total = consume(packet, s.at, 1, 2, 3, 4, 5, 6, 7, 8);
}
";

#[test]
fn object_charges_aggregate_result_storage_and_outgoing_arguments() {
    let ir = program(AGGREGATES);
    for cc in ["gcc", "clang"] {
        let dir = TempDir::new("stack-aggregates");
        let built = build(&ir, dir.path(), cc, "-O0", &[])
            .unwrap_or_else(|e| panic!("{cc}: {e}: {}", e.details));
        let stack = built.stack.unwrap();
        let step = checked(&stack, "zorn_ce_1_c_step");
        // The caller holds pack's result and an outgoing by-value copy, plus four stack-passed
        // scalar arguments (ctx and the other five scalar arguments fit in integer registers).
        assert!(step.frame >= 2 * 32768 + 4 * 8, "{cc}: {step:?}");
        assert!(step.bound < 2 * 32768 + 4096, "{cc}: {step:?}");
        // These wrappers and callees forward their result pointer or use the caller's argument
        // area; they must not be charged for another copy of a large aggregate.
        for name in ["zorn_g_init", "zorn_g_step", "zorn_ce_1_c_init", "zorn_fn_pack", "zorn_fn_consume"] {
            let frame = checked(&stack, name);
            assert!((CHECKED_OVERHEAD..4096).contains(&frame.bound), "{cc}: {frame:?}");
        }
    }
}

const LIVE: &str = "\
struct Item { x: u8 }
struct Group { items: [Item; 2] }
struct State { group: Group, at: usize }
cell c { state: State; caps: []; }
fn c.init() -> State { return State { group: Group { items: [Item { x: 7 }; 2] }, at: 0 }; }
fn c.step(inout s: State, dt: f64) -> void {}
";
const LOCAL: u64 = 48 * 1024;

#[test]
fn patch_codegen_matches_canonical_path_and_rejects_stale_outcomes() {
    let live = program(LIVE);
    let hash = zorn_ir::finalize(&live, None).unwrap().ir_hash;
    let source = format!("patch c base #{hash} {{ fn c.step(inout s: State, dt: f64) -> void {{ assert s.at < 2; }} }}");
    let (ast, diagnostics) = zorn_syntax::parse_program(&source, "patch.zorn");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let FileKind::Patch(decl) = ast.unwrap().kind else { panic!("expected a patch") };
    let platform = Platform::base();
    let mut outcome = verify_patch(&live, &[], &[], &decl, platform, &Options { warnings: false });
    let mut patch = PatchBuild::new(&live, &outcome, &source).unwrap();
    let triple = "x86_64-unknown-linux-gnu";
    let lineage = zorn_ir::Lineage { base_ir_hash: hash, migration: None };
    let opts = zorn_codegen_c::GenOptions { platform, lineage: Some(&lineage), triple };
    let expected = zorn_codegen_c::generate(&patch.merged, &opts).unwrap();
    let actual = generate_patch(&patch, platform, triple).unwrap();
    assert_eq!(actual.c_source, expected.c_source);
    assert_eq!(actual.ir_json, expected.ir_json);
    assert!(!actual.trap_sites.is_empty());

    // Public IR mutations must take the fully validated path rather than reuse the snapshot.
    patch.merged.expression_types[0] = Some("bool".into());
    assert!(generate_patch(&patch, platform, triple).is_err());
    outcome.merged.as_mut().unwrap().manifest.base_ir_hash = Some("0".repeat(64));
    assert!(PatchBuild::new(&live, &outcome, &source).is_err());
}

#[test]
fn eval_and_exec_bound_wrappers_and_body_storage_separately() {
    let live = program(LIVE);
    let eval = check_eval(&live, &format!("[state.group.items[0].x; {F}]")).unwrap();
    let exec = check_exec(&live, &format!(
        "let bytes = [state.group.items[0].x; {LOCAL}]; state.group.items[0].x = bytes[state.at];"
    ), None).unwrap();
    for cc in ["gcc", "clang"] {
        let dir = TempDir::new("stack-unit");
        let opts = BuildOptions { cc: Some(cc.into()), opt: "-O0".into(), ..BuildOptions::default() };
        for (unit, local) in [(&eval, 0), (&exec, LOCAL)] {
            let stack = build_unit(&live, unit, Platform::base(), dir.path(), &opts)
                .unwrap_or_else(|e| panic!("{cc} {:?}: {e}: {}", unit.kind(), e.details)).stack.unwrap();
            // The aggregate eval writes into caller-provided result storage. The exec materializes
            // a real local in its checked body, not in the descriptor wrapper that calls it.
            let wrapper = checked(&stack, "zorn_g_run");
            let body = checked(&stack, "zorn_g_unit");
            assert!((CHECKED_OVERHEAD..4096).contains(&wrapper.bound), "{cc} {:?}: {wrapper:?}", unit.kind());
            assert!((local + CHECKED_OVERHEAD..local + 4096).contains(&body.bound), "{cc} {:?}: {body:?}", unit.kind());
        }
    }
}

#[test]
fn migration_wrapper_charges_derived_frames_but_stops_at_user_check() {
    let live = program(LIVE);
    let ir_hash = zorn_ir::finalize(&live, None).unwrap().ir_hash;
    let item_hash = &live.types["Item"].type_hash;
    let source = format!("\
patch c base #{ir_hash} {{
    struct Item {{ x: u8, y: u8 }}
    fn c.init() -> State {{ return State {{ group: Group {{ items: [Item {{ x: 7, y: 0 }}; 2] }}, at: 0 }}; }}
    migrate Item#{item_hash} -> Item (old) {{
        let bytes = [old.x; {LOCAL}];
        return Item {{ x: bytes[0], y: bytes[1] }};
    }}
}}
");
    let (ast, diagnostics) = zorn_syntax::parse_program(&source, "stack-patch.zorn");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let FileKind::Patch(decl) = ast.unwrap().kind else { panic!("expected a patch") };
    let platform = Platform::base();
    let outcome = verify_patch(&live, &[], &[], &decl, platform, &Options { warnings: false });
    let patch = PatchBuild::new(&live, &outcome, &source)
        .unwrap_or_else(|e| panic!("{e}: {:?}", outcome.diagnostics));
    let plan = &outcome.plan.as_ref().unwrap().plan;
    let symbol = |ty| format!("zorn_m_{}", plan.iter().position(|s| s.to_type == ty).unwrap());
    let root = symbol("State");
    let user = symbol("Item");

    for cc in ["gcc", "clang"] {
        let dir = TempDir::new("stack-migration");
        let opts = BuildOptions { cc: Some(cc.into()), opt: "-O0".into(), ..BuildOptions::default() };
        let stack = build_patch_bundle(&patch, platform, dir.path(), &opts)
            .unwrap_or_else(|e| panic!("{cc}: {e}: {}", e.details)).stack.unwrap();
        let derived = stack.unchecked.iter().find(|f| f.function == root).unwrap();
        let wrapper = checked(&stack, "zorn_g_migrate");
        let conversion = checked(&stack, &user);
        assert!(derived.bound >= derived.frame + UNCHECKED_OVERHEAD, "{cc}: {derived:?}");
        assert_eq!(wrapper.bound, wrapper.frame + CHECKED_OVERHEAD + derived.bound, "{cc}: {stack:?}");
        assert!(wrapper.bound < 4096, "{cc}: {wrapper:?}");
        assert!((LOCAL + CHECKED_OVERHEAD..LOCAL + 4096).contains(&conversion.bound), "{cc}: {conversion:?}");
    }
}

fn assert_generated_stack_limit(cc: &str, source: &str, roots: &[String], pad: &str, charged: &str) {
    // Add a real native local after source verification so the 64 KiB language limit does not
    // prevent us from exercising the native admission boundary in the generated object.
    let prefix = format!("static void {pad}(");
    let signature = source.lines().find(|line| line.starts_with(&prefix) && !line.ends_with(';'))
        .unwrap_or_else(|| panic!("no generated definition for {pad}"));
    let start = format!("{signature}\n{{\n");
    let source = source.replacen(&start, &format!("{start}\
    _Alignas(16) volatile unsigned char stack_pad[FRAME_BYTES];\n\
    stack_pad[0] = 1;\n\
    (void)stack_pad[0];\n"), 1);
    let qualify = |bytes| {
        let dir = TempDir::new("stack-generated-limit");
        fs::write(dir.path().join("zorn_rt.h"), RT_HEADER).unwrap();
        let object = sized_object(&dir, cc, "-O0", &source, bytes);
        qualify_stack(dir.path(), &object, roots, cc)
    };

    // Calibrate the compiler's fixed charge; the boundary builds change the real frame size
    // by whole alignment slots. Acceptance and the structured rejection are tested independently.
    let bytes = 64 * 1024;
    let baseline = qualify(bytes).unwrap_or_else(|e| panic!("{cc}: {e}: {}", e.details));
    let baseline_bound = checked(&baseline, charged).bound;
    assert!((bytes..F).contains(&baseline_bound), "{cc}: {baseline:?}");
    let exact_bytes = bytes + F - baseline_bound;
    assert_eq!(exact_bytes % 16, 0, "{cc}: {baseline:?}");
    let exact = qualify(exact_bytes).unwrap_or_else(|e| panic!("{cc}: {e}: {}", e.details));
    assert_eq!(exact.limit, F, "{cc}");
    assert_eq!(exact.max_bound, F, "{cc}: {exact:?}");
    assert_eq!(checked(&exact, charged).bound, F, "{cc}: {exact:?}");

    let err = qualify(exact_bytes + 16).unwrap_err();
    assert_eq!(err.code, "E_CC_FAILED", "{cc}: {err}");
    assert_eq!(err.details["function"], charged, "{cc}: {err}");
    assert_eq!(err.details["limit"], F, "{cc}: {err}");
    assert_eq!(err.details["bound"], F + 16, "{cc}: {err}");
}

#[test]
fn migration_object_stack_limit_is_inclusive() {
    let live = program("\
struct Item { x: u8 }
struct State { item: Item }
cell c { state: State; caps: []; }
fn c.init() -> State { return State { item: Item { x: 7 } }; }
fn c.step(inout s: State, dt: f64) -> void {}
");
    let ir_hash = zorn_ir::finalize(&live, None).unwrap().ir_hash;
    let item_hash = &live.types["Item"].type_hash;
    let source = format!("\
patch c base #{ir_hash} {{
    struct Item {{ x: u8, y: u8 }}
    fn c.init() -> State {{ return State {{ item: Item {{ x: 7, y: 0 }} }}; }}
    migrate Item#{item_hash} -> Item (old) {{ return Item {{ x: old.x, y: 0 }}; }}
}}
");
    let (ast, diagnostics) = zorn_syntax::parse_program(&source, "stack-limit-patch.zorn");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let FileKind::Patch(decl) = ast.unwrap().kind else { panic!("expected a patch") };
    let platform = Platform::base();
    let outcome = verify_patch(&live, &[], &[], &decl, platform, &Options { warnings: false });
    let patch = PatchBuild::new(&live, &outcome, &source)
        .unwrap_or_else(|e| panic!("{e}: {:?}", outcome.diagnostics));
    let plan = &outcome.plan.as_ref().unwrap().plan;
    let symbol = |ty| format!("zorn_m_{}", plan.iter().position(|s| s.to_type == ty).unwrap());
    let derived = symbol("State");
    let user = symbol("Item");
    let generated = generate_patch(&patch, platform, "x86_64-unknown-linux-gnu").unwrap();

    for cc in ["gcc", "clang"] {
        // A derived conversion consumes the wrapper's budget; the user conversion renews it.
        for (pad, charged) in [(derived.as_str(), "zorn_g_migrate"), (user.as_str(), user.as_str())] {
            assert_generated_stack_limit(cc, &generated.c_source, &generated.checked_functions, pad, charged);
        }
    }
}

#[test]
fn unit_object_stack_limit_is_inclusive() {
    let live = program(LIVE);
    let exec = check_exec(&live, "state.at = 1;", None).unwrap();
    let generated = generate_unit(&live, &exec, Platform::base()).unwrap();
    for cc in ["gcc", "clang"] {
        assert_generated_stack_limit(cc, &generated.c_source, &generated.checked_functions, "zorn_g_unit", "zorn_g_unit");
    }
}

#[test]
fn non_x86_64_stack_profile_is_unsupported() {
    let dir = TempDir::new("stack-unsupported-target");
    // This is a real Clang target probe; an empty preprocessor input needs no cross sysroot.
    let err = build(&program(LIVE), dir.path(), "clang --target=aarch64-unknown-linux-gnu", "-O2", &[])
        .unwrap_err();
    assert_eq!(err.code, "E_TARGET_UNSUPPORTED", "{err}: {}", err.details);
    assert_eq!(err.details["family"], "clang", "{err}: {}", err.details);
}
