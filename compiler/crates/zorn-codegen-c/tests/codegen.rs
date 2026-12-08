//! Bundle builder and code generator acceptance tests (ticket tk-b077e4).

mod common;

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use zorn_codegen_c::{BuildOptions, StackPolicy, SYMBOL_ALLOW_LIST};
use common::*;
use serde_json::Value;

const COUNTER: &str = include_str!("../../zorn-syntax/tests/fmt/counter.zorn");

fn line_col(source: &str, needle: &str) -> (u64, u64) {
    let at = source.find(needle).unwrap_or_else(|| panic!("{needle} not in source"));
    let before = &source[..at];
    let line = before.matches('\n').count() as u64 + 1;
    let col = before.rsplit('\n').next().unwrap().chars().count() as u64 + 1;
    (line, col)
}

#[test]
fn counter_builds_cleanly_with_each_compiler() {
    let ir = program(COUNTER);
    let ccs = compilers();
    assert!(!ccs.is_empty(), "no C compiler found");
    for cc in ccs {
        let dir = TempDir::new("counter-clean");
        let r = build(&ir, dir.path(), cc, "-O2", &[]).unwrap_or_else(|e| panic!("{cc}: {e} {}", e.details));
        assert_eq!(r.cc_output, "", "{cc} printed diagnostics");
        assert!(r.flags.join(" ").starts_with("-std=c17 -O2 -fPIC -shared -fvisibility=hidden -fno-strict-aliasing -ffp-contract=off -Wall -Wextra -Wpedantic -Werror"));
        assert_eq!(r.symbols.exported, ["zorn_cell_describe"]);
        for s in &r.symbols.undefined {
            assert!(SYMBOL_ALLOW_LIST.contains(&s.as_str()) || s.starts_with("__cxa_finalize") || s.starts_with("_ITM_")
                || s == "__gmon_start__", "{cc}: unexpected undefined symbol {s}");
        }
        // The compiler's own startup objects contribute writable symbols even to an empty DSO.
        let control = compile_object(dir.path(), cc, "-O2", "int control; _Thread_local int tls_control;");
        let mut startup = writable_symbols(&control);
        assert!(startup.remove("control") && startup.remove("tls_control"), "{cc}: incomplete object symbol table");
        let symbols = writable_symbols(&r.binary);
        assert!(symbols.is_subset(&startup), "{cc}: writable cell symbols: {:?}", symbols.difference(&startup));
        let stack = r.stack.as_ref().expect("qualified build has a stack report");
        assert!(stack.max_bound <= stack.limit && !stack.checked.is_empty());
        for f in ["manifest.json", "ir.json", "source.zorn", "generated.c", "zorn_rt.h"] {
            assert!(dir.path().join(f).is_file(), "{f} missing");
        }
        assert_eq!(r.binary.file_name().unwrap().to_string_lossy(), format!("cell-{}.so", &r.bundle_hash[..16]));
        let manifest: Value = serde_json::from_slice(&std::fs::read(dir.path().join("manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest["bundle_hash"], r.bundle_hash.as_str());
        assert_eq!(manifest["trap_site_count"], r.generated.trap_sites.len());
        assert_eq!(manifest["target"]["triple"], "x86_64-unknown-linux-gnu");
        let run = run_cell(&r.binary, false, &["--ticks".into(), "3".into()]);
        assert_eq!(run.json["status"], "running", "{}", run.stderr);
        assert_eq!(run.json["state"]["count"], 3);
    }
}
#[test]
fn partitioned_bundle_matches_standalone_generated_c() {
    let mut source = String::from(
        "struct S { count: i64 }
         cell c { state: S; caps: []; invariant: state.count >= 0; }
         fn c.init() -> S { return S { count: 0 }; }
         fn c.step(inout s: S, dt: f64) -> void {
             let mut rows: Seq<Seq<Bytes>> = seq_new();
             s.count = f29(s.count);
         }
         fn f0(n: i64) -> i64 { return n + 1; }\n",
    );
    for i in 1..30 {
        source.push_str(&format!("fn f{i}(n: i64) -> i64 {{ return f{}(n); }}\n", i - 1));
    }
    let ir = program(&source);
    for cc in compilers() {
        let dir = TempDir::new("partition-differential");
        let bundle = build(&ir, dir.path(), cc, "-O2", &[]).unwrap_or_else(|e| panic!("{cc}: {e} {}", e.details));
        let standalone = dir.path().join("standalone.so");
        let output = Command::new(cc)
            .args(["-std=c17", "-O2", "-fPIC", "-shared", "-fvisibility=hidden", "-fno-strict-aliasing", "-ffp-contract=off"])
            .arg(dir.path().join("generated.c")).arg("-o").arg(&standalone).output().unwrap();
        assert!(output.status.success(), "{cc}: {}", String::from_utf8_lossy(&output.stderr));
        let args = ["--ticks".into(), "2".into()];
        let partitioned = run_cell(&bundle.binary, false, &args);
        let cold = run_cell(&standalone, false, &args);
        assert_eq!(partitioned.json, cold.json, "{cc}: {} / {}", partitioned.stderr, cold.stderr);
        assert_eq!(partitioned.json["state"]["count"], 2);
        assert_eq!(bundle.symbols.exported, ["zorn_cell_describe"]);
    }
}


#[test]
fn nested_blocks_and_calls_roundtrip_and_generate_at_the_syntax_limits() {
    let source = format!(
        "struct S {{ count: i64 }}
         cell c {{ state: S; caps: []; }}
         fn c.init() -> S {{ return S {{ count: 0 }}; }}
         fn id(n: i64) -> i64 {{ return n; }}
         fn c.step(inout s: S, dt: f64) -> void {{ {}s.count = {}1{}; {} }}",
        "if true {".repeat(127), "id(".repeat(127), ")".repeat(127), "}".repeat(127),
    );
    let original = zorn_ir::finalize(&program(&source), None).unwrap();
    let decoded = zorn_ir::parse(&original.ir_json).unwrap();
    let generated = zorn_codegen_c::generate(&decoded, &zorn_codegen_c::GenOptions {
        platform: zorn_check::Platform::base(), lineage: None, triple: "x86_64-unknown-linux-gnu",
    }).unwrap();
    assert_eq!(generated.ir_json, original.ir_json);
    assert_eq!(generated.ir_hash, original.ir_hash);
    assert_eq!(generated.manifest.functions["c.step"].body_hash, original.fn_body_hashes["c.step"]);
}

fn writable_symbols(so: &std::path::Path) -> std::collections::BTreeSet<String> {
    let out = Command::new("objdump").arg("-t").arg(so).output().expect("objdump is required");
    assert!(out.status.success(), "objdump: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().lines().filter_map(|line| {
        let mut cols = line.split_whitespace().rev();
        let name = cols.next()?;
        cols.next()?; // symbol size
        let section = cols.next()?;
        matches!(section, ".data" | ".bss" | ".tdata" | ".tbss").then(|| name.to_owned())
    }).collect()
}

#[test]
fn generated_c_has_only_the_fixed_warning_prologue() {
    let dir = TempDir::new("pragma");
    build(&program(COUNTER), dir.path(), compilers()[0], "-O2", &[]).unwrap();
    let source = std::fs::read_to_string(dir.path().join("generated.c")).unwrap();
    // Independent allow-list: expanding the generator's suppressions must fail this test.
    let mut lines = source.lines();
    for warning in [
        "-Wpragmas", "-Wunknown-warning-option", "-Wunused-parameter", "-Wunused-variable",
        "-Wunused-but-set-variable", "-Wunused-function", "-Winfinite-recursion",
        "-Wtautological-compare", "-Wtype-limits", "-Wparentheses-equality", "-Wself-assign",
        "-Wmaybe-uninitialized", "-Woverlength-strings",
    ] {
        assert_eq!(lines.next().unwrap(), format!("#pragma GCC diagnostic ignored \"{warning}\""));
    }
    for line in lines {
        if let Some(directive) = line.trim_start().strip_prefix('#') {
            assert!(!directive.trim_start().starts_with("pragma"), "unexpected directive: {line}");
        }
    }
}

#[test]
fn fresh_state_size_mismatch_fails_the_c_layout_assertion() {
    let dir = TempDir::new("fresh-layout");
    let ccs = compilers();
    build(&program(COUNTER), dir.path(), ccs[0], "-O2", &[]).unwrap();
    let path = dir.path().join("generated.c");
    let source = std::fs::read_to_string(&path).unwrap();
    // Change the C layout, not the IDL or the generated proof.
    std::fs::write(&path, source.replacen("} zorn_t_CounterState;", "    uint64_t extra;\n} zorn_t_CounterState;", 1)).unwrap();
    for cc in ccs {
        let out = Command::new(cc).args(["-std=c17", "-fsyntax-only"]).arg(&path).output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && stderr.contains("IDL sizeof mismatch: CounterState"), "{cc}: {stderr}");
    }
}

#[test]
fn bundle_hash_is_sha256_of_generated_c() {
    use sha2::{Digest, Sha256};
    let ir = program(COUNTER);
    let dir = TempDir::new("hash");
    let r = build(&ir, dir.path(), compilers()[0], "-O2", &[]).unwrap();
    let c = std::fs::read(dir.path().join("generated.c")).unwrap();
    let hex: String = Sha256::digest(&c).iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(hex, r.bundle_hash);
    assert_eq!(std::fs::read_to_string(dir.path().join("zorn_rt.h")).unwrap(), zorn_codegen_c::RT_HEADER);
}

#[test]
fn builds_are_deterministic() {
    let src = std::fs::read_to_string(repo().join("tests/conformance/run/enum_option_match.zorn")).unwrap();
    let a = TempDir::new("det-a");
    let b = TempDir::new("det-b");
    let ra = build(&program(&src), a.path(), compilers()[0], "-O2", &[]).unwrap();
    let rb = build(&program(&src), b.path(), compilers()[0], "-O2", &[]).unwrap();
    assert_eq!(ra.bundle_hash, rb.bundle_hash);
    for f in ["generated.c", "manifest.json", "ir.json", "source.zorn"] {
        assert_eq!(std::fs::read(a.path().join(f)).unwrap(), std::fs::read(b.path().join(f)).unwrap(), "{f} differs");
    }
}

const SHORT_CIRCUIT: &str = "\
fn bomb() -> bool {
    assert false;
    return true;
}

fn later() -> i32 {
    assert false;
    return 1;
}

struct State {
    x: i32,
    zero: i32,
    a: bool,
    b: bool,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { x: 0, zero: 0, a: true, b: false };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.a = false && bomb();
    s.b = true || bomb();
    s.x = s.x + 1;
    s.x = s.x / s.zero + later();
}
";

#[test]
fn short_circuit_skips_traps_and_first_trap_has_its_position() {
    let ir = program(SHORT_CIRCUIT);
    for cc in compilers() {
        for opt in ["-O0", "-O2"] {
            let dir = TempDir::new("short");
            let r = build(&ir, dir.path(), cc, opt, &[]).unwrap();
            let run = run_cell(&r.binary, false, &[]);
            let j = &run.json;
            assert_eq!(j["status"], "parked", "{cc} {opt}: {j}");
            assert_eq!(j["trap"]["code"], "TRAP_DIV_ZERO", "{cc} {opt}: {j}");
            assert_eq!(j["trap"]["fn"], "counter.step");
            let (line, col) = line_col(&r.generated.source, "s.x / s.zero");
            assert_eq!((j["trap"]["line"].as_u64().unwrap(), j["trap"]["col"].as_u64().unwrap()), (line, col));
            assert_eq!(j["trap"]["what"], "s.x / s.zero");
            // Mutations before the trap stay; the skipped operands never ran.
            assert_eq!(j["state"]["x"], 1);
            assert_eq!(j["state"]["a"], false);
            assert_eq!(j["state"]["b"], true);
        }
    }
}

const RICH: &str = "\
enum Kind { Small, Large, Huge }

struct Item {
    kind: Kind,
    weight: i32,
    tags: [[u8; 3]; 2],
}

struct Bag {
    items: Arena<Item>,
    best: Option<Handle<Item>>,
}

struct State {
    bags: [Bag; 2],
    grid: [[i32; 4]; 3],
    last: Option<Item>,
    kinds: [Kind; 3],
    spare: Bag,
    total: i64,
    ticks: i32,
}

cell counter {
    state: State;
    caps: [];
    invariant: state.ticks >= 0;
}

fn classify(weight: i32) -> Kind {
    if weight < 10 {
        return Kind::Small;
    } else if weight < 100 {
        return Kind::Large;
    }
    return Kind::Huge;
}

fn make(weight: i32) -> Item {
    return Item { kind: classify(weight), weight: weight, tags: [[1, 2, 3], [4, 5, 6]] };
}

fn fill(inout bag: Bag, base: i32) -> void {
    let mut scratch = Bag { items: arena_new(), best: None };
    arena_alloc(inout scratch.items, make(base));
    for i in 0..3 {
        let h = arena_alloc(inout bag.items, make(base * cast<i32>(i)));
        bag.best = Some(h);
    }
}

fn weigh(in bag: Bag) -> i64 {
    let mut total: i64 = 0;
    for h in handles(in bag.items) {
        total += cast<i64>(bag.items[h].weight);
        match bag.items[h].kind {
            Kind::Huge => { total += 1000; },
            _ => {},
        }
    }
    return total;
}

fn counter.init() -> State {
    return State {
        bags: [Bag { items: arena_new(), best: None }, Bag { items: arena_new(), best: None }],
        grid: [[0; 4]; 3],
        last: None,
        kinds: [Kind::Small; 3],
        spare: Bag { items: arena_new(), best: None },
        total: 0,
        ticks: 0,
    };
}

fn counter.step(inout s: State, dt: f64) -> void {
    fill(inout s.bags[0], 7);
    fill(inout s.bags[1], 60);
    match s.bags[1].best {
        Some(h) => {
            s.last = arena_get(in s.bags[1].items, h);
            assert arena_free(inout s.bags[1].items, h);
        },
        None => {},
    }
    s.grid[cast<usize>(s.ticks) % 3][1] += cast<i32>(s.bags[0].items[unwrap(s.bags[0].best)].tags[1][2]);
    s.kinds[cast<usize>(s.ticks) % 3] = unwrap(s.last).kind;
    s.total = weigh(in s.bags[0]) + weigh(in s.bags[1]);
    let mut moved = Bag { items: arena_new(), best: None };
    arena_alloc(inout moved.items, make(1));
    swap(inout s.spare, inout s.bags[0]);
    swap(inout s.spare, inout s.bags[1]);
    s.ticks += 1;
}
";

#[test]
fn rich_cell_runs_clean_under_sanitizers() {
    let ir = program(RICH);
    let cc = compilers()[0];
    let dir = TempDir::new("rich-asan");
    let r = build(&ir, dir.path(), cc, "-O1", SANITIZE).unwrap_or_else(|e| panic!("{e} {}", e.details));
    assert!(r.stack.is_none(), "a sanitized build claims no stack bound");
    let run = run_cell(&r.binary, true, &["--ticks".into(), "4".into()]);
    assert_eq!(run.code, Some(0), "{}\n{}", run.json, run.stderr);
    assert_eq!(run.json["status"], "running", "{}", run.json);
    assert_eq!(run.json["state"]["ticks"], 4);
    assert_eq!(run.json["state"]["last"]["some"]["kind"], "Huge");
    assert_eq!(run.json["state"]["last"]["some"]["weight"], 120);
    assert_eq!(run.json["state"]["grid"], serde_json::json!([[0, 12, 0, 0], [0, 6, 0, 0], [0, 6, 0, 0]]));
    // Owned locals are destroyed at scope exit: the state and the slot and generation blocks of its
    // three arenas remain, nothing from the scratch bags.
    assert_eq!(run.json["domain_blocks"], 7);
    // Plain build: same observable result.
    let dir2 = TempDir::new("rich");
    let r2 = build(&ir, dir2.path(), cc, "-O2", &[]).unwrap();
    let run2 = run_cell(&r2.binary, false, &["--ticks".into(), "4".into()]);
    assert_eq!(run.json["state"], run2.json["state"]);
}

#[test]
fn invalid_enum_in_state_traps() {
    let src = "\
enum Mode { Off, On }

struct State {
    mode: Mode,
    n: i32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { mode: Mode::Off, n: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    match s.mode {
        Mode::Off => { s.n = 1; },
        Mode::On => { s.n = 2; },
    }
}
";
    let ir = program(src);
    let dir = TempDir::new("enum-poke");
    let r = build(&ir, dir.path(), compilers()[0], "-O2", &[]).unwrap();
    let run = run_cell(&r.binary, false, &["--poke".into(), "0=7".into()]);
    assert_eq!(run.json["trap"]["code"], "TRAP_INVALID_STATE", "{}", run.json);
    assert_eq!(run.json["trap"]["fn"], "counter.step");
    assert_eq!(run.json["status"], "parked");
}

#[test]
fn violated_invariant_is_reported_by_index() {
    let src = COUNTER.replace("step_size: 1 }", "step_size: 0 }");
    let ir = program(&src);
    let dir = TempDir::new("inv");
    let r = build(&ir, dir.path(), compilers()[0], "-O2", &[]).unwrap();
    let run = run_cell(&r.binary, false, &[]);
    assert_eq!(run.json["status"], "init_failed", "{}", run.json);
    assert_eq!(run.json["invariant"], 0);
}

#[test]
fn rebuilding_a_loaded_bundle_does_not_disturb_the_process() {
    let ir = program(COUNTER);
    let dir = TempDir::new("reload");
    let cc = compilers()[0];
    let first = build(&ir, dir.path(), cc, "-O2", &[]).unwrap();
    let mut child = Command::new(mini_host(false)).arg(&first.binary).args(["--ticks", "5", "--wait"])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    out.read_line(&mut line).unwrap();
    assert!(line.contains("\"loaded\":true"), "{line}");
    let inode = |p: &std::path::Path| std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(p).unwrap());
    let before = inode(&first.binary);
    // The same program again (same file name, replaced by rename) and a different program.
    let again = build(&ir, dir.path(), cc, "-O2", &[]).unwrap();
    assert_eq!(again.binary, first.binary);
    assert_ne!(inode(&again.binary), before, "the loaded .so was rewritten in place");
    let other = build(&program(&COUNTER.replace("step_size: 1 }", "step_size: 2 }")), dir.path(), cc, "-O2", &[]).unwrap();
    assert_ne!(other.binary, first.binary);
    child.stdin.take().unwrap().write_all(b"go\n").unwrap();
    line.clear();
    out.read_line(&mut line).unwrap();
    assert!(child.wait().unwrap().success());
    let j: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(j["status"], "running");
    assert_eq!(j["state"]["count"], 5, "{j}");
}

#[test]
fn compiler_failure_is_e_cc_failed_with_output() {
    let ir = program(COUNTER);
    let dir = TempDir::new("ccfail");
    let e = build(&ir, dir.path(), compilers()[0], "-O2", &["-DZORN_RT_ABI_VERSION=zorn_missing_helper"]).unwrap_err();
    assert_eq!(e.code, "E_CC_FAILED");
    assert!(e.details["output"].as_str().unwrap().contains("ZORN_RT_ABI_VERSION"), "{}", e.details);
    assert!(!dir.path().join("manifest.json").exists(), "a failed build publishes nothing");
}

#[test]
fn failed_rebuild_preserves_published_binary() {
    use std::os::unix::fs::MetadataExt;
    let ir = program(COUNTER);
    let dir = TempDir::new("preserve");
    let cc = compilers()[0];
    let binary = build(&ir, dir.path(), cc, "-O2", &[]).unwrap().binary;
    let before = std::fs::read(&binary).unwrap();
    let inode = std::fs::metadata(&binary).unwrap().ino();
    let e = build(&ir, dir.path(), cc, "-O2", &["-DZORN_RT_ABI_VERSION=zorn_missing_helper"]).unwrap_err();
    assert_eq!(e.code, "E_CC_FAILED");
    assert!(e.details["output"].as_str().unwrap().contains("ZORN_RT_ABI_VERSION"));
    assert_eq!(std::fs::metadata(&binary).unwrap().ino(), inode);
    assert!(std::fs::read(binary).unwrap() == before, "failed rebuild modified the published binary");
}

fn query(so: &std::path::Path, ticks: u32, method: &str, params: Value) -> Value {
    let run = run_cell(so, false, &["--ticks".into(), ticks.to_string(), "--query".into(), method.into(), params.to_string()]);
    assert_eq!(run.code, Some(0), "{}: {}", run.json, run.stderr);
    assert_eq!(run.json["query"]["ok"], true, "{}", run.json);
    run.json
}

#[test]
fn bundle_ir_and_source_match_the_loaded_descriptor_bytes() {
    let dir = TempDir::new("embedded");
    let bundle = build(&program(COUNTER), dir.path(), compilers()[0], "-O2", &[]).unwrap();
    for (format, file) in [("ir", "ir.json"), ("zorn", "source.zorn")] {
        let bytes = std::fs::read(dir.path().join(file)).unwrap();
        std::fs::remove_file(dir.path().join(file)).unwrap();
        let host = query(&bundle.binary, 0, "source", serde_json::json!({"format":format}));
        assert_eq!(host["query"]["result"]["text"].as_str().unwrap().as_bytes(), bytes, "{file}");
    }
}

#[test]
fn unknown_profiles_are_unsupported() {
    let ir = program(COUNTER);
    let dir = TempDir::new("profile");
    let cc = compilers()[0];
    let e = build(&ir, dir.path(), &format!("{cc} -U__GNUC__ -U__clang__"), "-O2", &[]).unwrap_err();
    assert_eq!(e.code, "E_TARGET_UNSUPPORTED", "{e}");
    let opts = BuildOptions { cc: Some(cc.into()), extra_cflags: vec!["-fno-inline".into()], stack: StackPolicy::Qualify, ..BuildOptions::default() };
    let e = zorn_codegen_c::build_bundle(&ir, zorn_check::Platform::base(), dir.path(), &opts).unwrap_err();
    assert_eq!(e.code, "E_TARGET_UNSUPPORTED");
    let opts = BuildOptions { cc: Some(cc.into()), opt: "-Ofast".into(), ..BuildOptions::default() };
    let e = zorn_codegen_c::build_bundle(&ir, zorn_check::Platform::base(), dir.path(), &opts).unwrap_err();
    assert_eq!(e.code, "E_TARGET_UNSUPPORTED");
}

/// A known launcher named `ccache` that records each command it runs, one argument per line with
/// a blank line after each command, and then runs it.
fn logging_launcher(dir: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let log = dir.join("invocations.log");
    let launcher = dir.join("ccache");
    // A concurrent fork could inherit the write fd of a freshly written executable.
    std::os::unix::fs::symlink(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/harness/ccache"), &launcher).unwrap();
    (launcher, log)
}

/// The arguments of the logged compilation of `generated.c`, without the compiler program and the
/// input and output arguments the builder appends.
fn logged_compile_flags(log: &std::path::Path, cc: &str) -> Vec<String> {
    let text = std::fs::read_to_string(log).unwrap();
    let mut compiles = text.split("\n\n").map(|c| c.lines().map(String::from).collect::<Vec<_>>())
        .filter(|c| c.iter().any(|a| a == "generated.c"));
    let argv = compiles.next().expect("the launcher ran the compilation");
    assert!(compiles.next().is_none(), "one compilation per build");
    assert_eq!(argv[0], cc);
    let tail = ["-I.", "generated.c", "-o", "generated.so"];
    assert_eq!(&argv[argv.len() - tail.len()..], tail);
    argv[1..argv.len() - tail.len()].to_vec()
}

fn manifest_flags(dir: &std::path::Path) -> String {
    let manifest: Value = serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).unwrap()).unwrap();
    manifest["build"]["flags"].as_str().expect("manifest records build.flags").to_string()
}

#[test]
fn compiler_arguments_are_admitted_and_recorded_whatever_carries_them() {
    let ir = program(COUNTER);
    let platform = zorn_check::Platform::base();
    for cc in compilers() {
        let tmp = TempDir::new("cc-args");
        let (launcher, log) = logging_launcher(tmp.path());
        let launched = format!("{} {cc}", launcher.display());

        // A known launcher is not a compiler argument: the build stays qualified, and the manifest
        // records exactly the arguments the compiler received.
        let dir = tmp.path().join("launcher");
        let opts = BuildOptions { cc: Some(launched.clone()), ..BuildOptions::default() };
        let r = zorn_codegen_c::build_bundle(&ir, platform, &dir, &opts).unwrap_or_else(|e| panic!("{cc}: {e} {}", e.details));
        assert!(r.stack.is_some(), "{cc}: a launcher keeps the build qualified");
        assert_eq!(r.profile.cc, [launcher.display().to_string(), cc.to_string()]);
        assert!(r.profile.args.is_empty());
        let logged = logged_compile_flags(&log, cc);
        assert_eq!(logged, r.flags, "{cc}");
        assert_eq!(manifest_flags(&dir), logged.join(" "), "{cc}");
        std::fs::remove_file(&log).unwrap();

        // The same harmless flag through either carrier: a qualified build rejects it.
        for (command, extra) in [(format!("{launched} -fno-inline"), vec![]), (launched.clone(), vec!["-fno-inline".to_string()])] {
            let opts = BuildOptions { cc: Some(command.clone()), extra_cflags: extra.clone(), ..BuildOptions::default() };
            let e = zorn_codegen_c::build_bundle(&ir, platform, &tmp.path().join("rejected"), &opts).unwrap_err();
            assert_eq!(e.code, "E_TARGET_UNSUPPORTED", "{command} {extra:?}: {e}");
            assert!(!tmp.path().join("rejected").exists(), "{command} {extra:?}: a rejected profile writes no bundle");
        }
        assert!(!log.exists() || !std::fs::read_to_string(&log).unwrap().contains("generated.c"), "{cc}: rejected before compiling");

        // An unqualified build accepts it through either carrier and records it where it was used.
        for (name, command, extra) in [("cc", format!("{launched} -fno-inline"), vec![]),
            ("extra", launched.clone(), vec!["-fno-inline".to_string()])]
        {
            let _ = std::fs::remove_file(&log);
            let dir = tmp.path().join(name);
            let opts = BuildOptions { cc: Some(command.clone()), extra_cflags: extra, stack: StackPolicy::Unqualified, ..BuildOptions::default() };
            let r = zorn_codegen_c::build_bundle(&ir, platform, &dir, &opts).unwrap_or_else(|e| panic!("{command}: {e} {}", e.details));
            assert!(r.stack.is_none());
            let logged = logged_compile_flags(&log, cc);
            assert!(logged.iter().any(|f| f == "-fno-inline"), "{command}: {logged:?}");
            assert_eq!(logged, r.flags, "{command}");
            assert_eq!(manifest_flags(&dir), logged.join(" "), "{command}");
            if name == "cc" {
                assert_eq!(r.profile.args, ["-fno-inline"]);
                assert_eq!(logged[0], "-fno-inline", "{command}: command arguments precede the fixed flags");
            }
        }
    }
}

/// Compiles `source` into `dir/obj.so` with stack-usage reports, as the bundle builder does.
fn compile_object(dir: &std::path::Path, cc: &str, opt: &str, source: &str) -> std::path::PathBuf {
    std::fs::write(dir.join("obj.c"), source).unwrap();
    let out = Command::new(cc).args(["-std=c17", opt, "-fPIC", "-shared", "-fvisibility=hidden", "-fstack-usage", "obj.c", "-o", "obj.so"])
        .current_dir(dir).output().unwrap();
    assert!(out.status.success(), "{cc}: {}", String::from_utf8_lossy(&out.stderr));
    dir.join("obj.so")
}

#[test]
fn stack_reports_without_a_bound_are_rejected() {
    let dir = TempDir::new("su");
    let object = dir.path().join("missing.so");
    let e = zorn_codegen_c::qualify_stack(dir.path(), &object, &["f".into()], "test").unwrap_err();
    assert_eq!(e.code, "E_CC_FAILED");
    std::fs::write(dir.path().join("g.su"), "generated.c:3:5:f\t48\tdynamic\n").unwrap();
    let e = zorn_codegen_c::qualify_stack(dir.path(), &object, &["f".into()], "test").unwrap_err();
    assert_eq!(e.code, "E_CC_FAILED");
    assert_eq!(e.details["qualifier"], "dynamic");
    std::fs::write(dir.path().join("g.su"), "generated.c:3:5:f\t48\tstatic\ngenerated.c:9:5:h\t100\tdynamic,bounded\n").unwrap();
    assert_eq!(zorn_codegen_c::read_stack_usage(dir.path(), "test").unwrap(), [("f".to_string(), 48), ("h".to_string(), 100)]);
    // Without machine code to read, the call edges are unproved.
    let e = zorn_codegen_c::qualify_stack(dir.path(), &object, &["f".into()], "test").unwrap_err();
    assert_eq!(e.code, "E_CC_FAILED");
}

#[test]
fn unchecked_call_edges_come_from_the_final_object() {
    if !have("objdump") { eprintln!("notice: objdump not found; the call-edge test is skipped"); return; }
    for cc in compilers() {
        // f -> a -> b and f -> c: the bound is the deepest unchecked chain, not the sum of all.
        let dir = TempDir::new("edges-path");
        let so = compile_object(dir.path(), cc, "-O0", "\
static int b(volatile char *p) { volatile char buf[200]; buf[0] = p[0]; return buf[0]; }
static int a(volatile char *p) { volatile char buf[100]; buf[0] = p[0]; return b(buf) + buf[0]; }
static int c(volatile char *p) { volatile char buf[250]; buf[0] = p[0]; return buf[0]; }
static int unused_by_f(volatile char *p) { volatile char buf[4000]; buf[0] = p[0]; return buf[0]; }
int f(int x) { volatile char buf[16]; buf[0] = (char)x; return a(buf) + c(buf); }
int g(int x) { volatile char buf[16]; buf[0] = (char)x; return unused_by_f(buf); }
");
        let r = zorn_codegen_c::qualify_stack(dir.path(), &so, &["f".into(), "g".into()], "test").unwrap_or_else(|e| panic!("{cc}: {e} {}", e.details));
        let frames: std::collections::BTreeMap<String, u64> = zorn_codegen_c::read_stack_usage(dir.path(), "test").unwrap().into_iter().collect();
        let call = |n: &str| frames[n] + 16;
        let f = r.checked.iter().find(|c| c.function == "f").unwrap();
        assert_eq!(f.bound, frames["f"] + 8 + 8 + 128 + (call("a") + call("b")).max(call("c")), "{cc}: {:?}", r);
        let g = r.checked.iter().find(|c| c.function == "g").unwrap();
        assert_eq!(g.bound, frames["g"] + 8 + 8 + 128 + call("unused_by_f"), "{cc}");
        assert_eq!(r.unchecked_path, call("unused_by_f"));
        assert!(r.to_json()["not_covered"].as_array().unwrap().iter().all(|n| !n.as_str().unwrap().contains("call edges")));

        // Recursion among unchecked functions has no bound.
        let dir = TempDir::new("edges-cycle");
        let so = compile_object(dir.path(), cc, "-O0", "\
static int r(volatile int *p, int n) { volatile int k = n; if (k > 0) return r(p, k - 1) + 1; return *p; }
int f(int x) { volatile int v = x; return r(&v, x); }
");
        let e = zorn_codegen_c::qualify_stack(dir.path(), &so, &["f".into()], "test").unwrap_err();
        assert_eq!(e.code, "E_CC_FAILED");
        assert_eq!(e.details["cycle"], serde_json::json!(["r", "r"]), "{cc}: {e}");
        // A checked function may recurse: every activation renews the bound.
        zorn_codegen_c::qualify_stack(dir.path(), &so, &["f".into(), "r".into()], "test").unwrap();

        // An indirect call can reach a local function only through its stored address.
        let dir = TempDir::new("edges-address");
        let so = compile_object(dir.path(), cc, "-O0", "\
static int helper(int x) { return x + 1; }
static int (*volatile table)(int) = helper;
int f(int x) { return table(x); }
");
        let e = zorn_codegen_c::qualify_stack(dir.path(), &so, &["f".into()], "test").unwrap_err();
        assert_eq!(e.details["function"], "helper", "{cc}: {e}");
        zorn_codegen_c::qualify_stack(dir.path(), &so, &["f".into(), "helper".into()], "test").unwrap();

        // Direct native calls must be allow-listed services.
        let dir = TempDir::new("edges-native");
        let so = compile_object(dir.path(), cc, "-O0", "\
#include <stdio.h>
#include <string.h>
int f(char *p, unsigned long n) { memset(p, 0, n); return 0; }
int g(void) { return puts(\"x\"); }
");
        let r = zorn_codegen_c::qualify_stack(dir.path(), &so, &["f".into()], "test").unwrap();
        assert_eq!(r.native_calls, ["memset"], "{cc}");
        let e = zorn_codegen_c::qualify_stack(dir.path(), &so, &["f".into(), "g".into()], "test").unwrap_err();
        assert_eq!(e.details["external"], serde_json::json!(["puts"]), "{cc}: {e}");
    }
}

#[test]
fn recursive_programs_qualify_at_every_optimization_level() {
    // GCC clones recursive functions (`.isra`, `.constprop`, `.part`) and splits cold paths; the
    // call graph of each final object must still bound every checked activation.
    for name in ["recursion_stack_overflow", "deadline_branching_recursion", "handles_mutation_during_iteration"] {
        let src = std::fs::read_to_string(repo().join(format!("tests/conformance/run/{name}.zorn"))).unwrap();
        let ir = program(&src);
        for cc in compilers() {
            for opt in ["-O0", "-O1", "-O2", "-O3", "-Os"] {
                let dir = TempDir::new("opt-matrix");
                let r = build(&ir, dir.path(), cc, opt, &[]).unwrap_or_else(|e| panic!("{name} {cc} {opt}: {e} {}", e.details));
                let s = r.stack.expect("qualified build");
                assert!(s.max_bound <= s.limit && !s.checked.is_empty(), "{name} {cc} {opt}");
                let sum: u64 = s.unchecked.iter().map(|u| u.frame + 16).sum();
                assert!(s.unchecked_path <= sum, "{name} {cc} {opt}: the longest path exceeds the sum");
                assert!(s.native_calls.iter().all(|n| SYMBOL_ALLOW_LIST.contains(&n.as_str())));
            }
        }
    }
}

#[test]
fn constprop_isra_clones_of_checked_activations_qualify() {
    // GCC 16 -O2 clones `finish_round` with both constant propagation and IPA-SRA and names the
    // clone `finish_round.constprop.isra` in its stack-usage report (tk-6b3944).
    let src = "\
extern \"C\" fn zorn_clock_now_ns() caps [clock] -> u64;
struct Round { count: u64, bytes: u64, elapsed_ns: u64 }
struct S { round: u64, started_ns: u64, mode: u8, results: [Round; 4] }
cell repro { state: S; caps: [clock]; }
fn finish_round(inout s: S, r: Round) caps [clock] -> void {
    let mut done = r;
    done.elapsed_ns = zorn_clock_now_ns() - s.started_ns;
    s.results[cast<usize>(s.round % 4)] = done;
    s.round += 1;
}
fn repro.init() -> S {
    let z = Round { count: 0, bytes: 0, elapsed_ns: 0 };
    return S { round: 0, started_ns: 0, mode: 1, results: [z; 4] };
}
fn repro.step(inout s: S, _dt: f64) caps [clock] -> void {
    if s.mode == 1 { finish_round(inout s, Round { count: s.round, bytes: 0, elapsed_ns: 0 }); }
    else { finish_round(inout s, Round { count: 1, bytes: s.round, elapsed_ns: 0 }); }
}
";
    let ir = program(src);
    for cc in compilers() {
        let dir = TempDir::new("constprop-isra");
        let r = build(&ir, dir.path(), cc, "-O2", &[]).unwrap_or_else(|e| panic!("{cc}: {e} {}", e.details));
        let s = r.stack.expect("qualified build");
        assert!(s.max_bound <= s.limit, "{cc}");
        let clones: Vec<&str> = s.checked.iter().map(|c| c.function.as_str())
            .filter(|f| f.contains(".constprop.") && f.contains(".isra.")).collect();
        // The pinned GCC makes the clone; without it this test would no longer cover tk-6b3944.
        assert!(cc != "gcc" || !clones.is_empty(), "gcc no longer clones finish_round; update the reproducer");
    }
}

#[test]
fn diag_codes_are_registered() {
    let tables = [zorn_codegen_c::DIAG_CODES, zorn_ir::DIAG_CODES, zorn_check::DIAG_CODES];
    for code in ["E_CC_FAILED", "E_TARGET_UNSUPPORTED", "E_INTERNAL"] {
        assert!(tables.iter().flat_map(|t| t.iter()).any(|info| info.code == code), "missing {code}");
    }
}

#[test]
fn discarded_results_and_owned_locals_are_destroyed() {
    let src = "\
struct Pool {
    items: Arena<i32>,
}

struct State {
    pool: Pool,
    pools: [Pool; 2],
    n: usize,
}

cell counter {
    state: State;
    caps: [];
}

fn fresh(seed: i32) -> Pool {
    let mut p = Pool { items: arena_new() };
    arena_alloc(inout p.items, seed);
    return move p;
}

fn size(in p: Pool) -> usize {
    return arena_len(in p.items);
}

fn counter.init() -> State {
    return State { pool: fresh(1), pools: [fresh(2), fresh(3)], n: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    fresh(4);
    let temp = [fresh(5), fresh(6)];
    s.pool = fresh(7);
    s.pools[0] = fresh(8);
    s.n += size(in fresh(9)) + size(in temp[1]);
}
";
    let ir = program(src);
    let cc = compilers()[0];
    let dir = TempDir::new("owned");
    let r = build(&ir, dir.path(), cc, "-O1", SANITIZE).unwrap_or_else(|e| panic!("{e} {}", e.details));
    let run = run_cell(&r.binary, true, &["--ticks".into(), "3".into()]);
    assert_eq!(run.code, Some(0), "{}\n{}", run.json, run.stderr);
    assert_eq!(run.json["status"], "running", "{}", run.json);
    assert_eq!(run.json["state"]["n"], 6);
    // The state block plus two blocks for each of the three live arenas.
    assert_eq!(run.json["domain_blocks"], 7, "{}", run.json);
}

/// Safepoints in counted loops (DESIGN.md §7.4): an unrecognized `while` polls on every back-edge;
/// a range with a constant trip count of at most `STRIP_ITERS` polls once before it starts; any
/// other range and every handles loop poll once per chunk of `STRIP_ITERS`.
#[test]
fn counted_loops_poll_once_per_chunk() {
    let src = "\
struct State {
    n: u32,
    t: u64,
    a: Arena<u32>,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { n: 5000, t: 0, a: arena_new() };
}

fn counter.step(inout s: State, dt: f64) -> void {
    for i in 0u32..4096 {
        s.t += cast<u64>(i);
    }
    for i in 0u32..4097 {
        s.t += cast<u64>(i);
    }
    for i in 0u32..s.n {
        s.t += cast<u64>(i);
    }
    for h in handles(in s.a) {
        s.t += cast<u64>(s.a[h]);
    }
    while s.n > 0 {
        s.n -= 1;
    }
}
";
    assert_eq!(zorn_codegen_c::STRIP_ITERS, 4096);
    let dir = TempDir::new("strip");
    build(&program(src), dir.path(), compilers()[0], "-O2", &[]).unwrap();
    let c = std::fs::read_to_string(dir.path().join("generated.c")).unwrap();
    let def = c.find("/* fn counter.step(").unwrap();
    let body = &c[def + c[def..].find("\n{\n").unwrap()..];
    let body = &body[..body.find("\n}\n").unwrap()];
    let lines: Vec<&str> = body.lines().map(str::trim).collect();
    // The first short loop shares the entry poll. Other polls are at the top of a `for (;;)`
    // (a chunk or a `while` back-edge), never inside a chunk.
    let mut entry = 0;
    let mut before = 0;
    let mut top = 0;
    for (k, l) in lines.iter().enumerate() {
        if !l.starts_with("zorn_safepoint(") { continue; }
        match lines[k - 1] {
            p if p.starts_with("zorn_stack_check(") => entry += 1,
            "for (;;) {" => top += 1,
            _ if lines[k + 1].starts_with("for (; ") => before += 1,
            p => panic!("unexpected poll after `{p}`:\n{body}"),
        }
    }
    assert_eq!((entry, before, top), (1, 0, 4), "{body}");
    assert_eq!(lines.iter().filter(|l| **l == "/* zorn_entry_safepoint_for_counted_loop */").count(), 1, "{body}");
    let chunks: Vec<&&str> = lines.iter().filter(|l| l.contains("zorn_strip_end_")).collect();
    assert_eq!(chunks.len(), 3, "{body}");
    assert!(chunks.iter().all(|l| l.ends_with(", 4096u);")), "{chunks:?}");
    assert!(chunks.iter().any(|l| l.contains("zorn_strip_end_u32(")), "{chunks:?}");
}

#[test]
fn owned_loop_exits_and_trap_keep_only_the_transferred_arena() {
    let ir = program("\
struct State { saved: Arena<i32>, ticks: i32 }
struct Holder { data: Arena<i32>, tag: i32 }
cell counter { state: State; caps: []; }
fn fresh(n: i32) -> Arena<i32> {
    let mut a: Arena<i32> = arena_new();
    arena_alloc(inout a, n);
    return move a;
}
fn work(inout s: State) -> void {
    let projected = Holder { data: fresh(33), tag: 17 };
    assert (move projected).tag == 17;
    let outer = fresh(11);
    for i in 0..3 {
        let local = fresh(22);
        if i == 0 { continue; }
        if i == 1 { break; }
    }
    let kept = fresh(s.ticks);
    s.saved = move kept;
    if s.ticks == 1 { return; }
    assert false;
}
fn counter.init() -> State { return State { saved: arena_new(), ticks: 0 }; }
fn counter.step(inout s: State, dt: f64) -> void { s.ticks += 1; work(inout s); }
");
    let dir = TempDir::new("owned-trap");
    let bundle = build(&ir, dir.path(), compilers()[0], "-O2", &[]).unwrap();
    for (ticks, status) in [(1, "running"), (2, "parked")] {
        let host = query(&bundle.binary, ticks, "inspect", serde_json::json!({"brief":true}));
        let info = &host["query"]["result"];
        assert_eq!(info["status"], status, "{info}");
        if ticks == 2 { assert_eq!(info["last_fault"]["trap"], "TRAP_ASSERT"); }
        assert_eq!(info["memory"]["live"]["blocks"], 3, "{info}");
        let value = &host["before"]["result"]["value"];
        assert_eq!(value["ticks"], ticks);
        assert_eq!(value["saved"]["items"][0]["value"], ticks, "{value}");
    }
}

#[test]
fn discarded_sequence_element_and_its_owned_children_are_freed() {
    let ir = program(r#"
        struct State { ticks: u8 }
        cell c { state: State; }
        fn c.init() -> State { return State { ticks: 0 }; }
        fn c.step(inout s: State, dt: f64) -> void {
            let mut rows: Seq<Seq<Bytes>> = seq_new();
            let mut row: Seq<Bytes> = seq_new();
            let mut data = bytes_new();
            bytes_push(inout data, 42u8);
            seq_push(inout row, move data);
            seq_push(inout rows, move row);
            seq_remove(inout rows, 0);
            s.ticks += 1;
        }
    "#);
    let dir = TempDir::new("seq-drop");
    let bundle = build(&ir, dir.path(), compilers()[0], "-O2", &[]).unwrap();
    let run = run_cell(&bundle.binary, false, &["--ticks".into(), "1".into()]);
    assert_eq!(run.json["status"], "running", "{}\n{}", run.json, run.stderr);
    assert_eq!(run.json["state"]["ticks"], 1);
    assert_eq!(run.json["domain_blocks"], 1, "only the root state should remain: {}", run.json);
}

#[test]
fn repeated_byte_push_keeps_contents_quota_and_safepoints() {
    let src = r#"
        struct State { data: Bytes }
        cell c { state: State; }
        fn fill(inout b: Bytes, lo: usize, hi: usize) -> void {
            for i in lo..hi { bytes_push(inout b, 0xa5u8); }
        }
        fn fill_const(inout b: Bytes) -> void {
            for i in 0usize..4097 { bytes_push(inout b, 0x5au8); }
        }
        fn c.init() -> State { return State { data: bytes_new() }; }
        fn c.step(inout s: State, dt: f64) -> void {
            fill(inout s.data, 0, 4097);
            fill_const(inout s.data);
            fill(inout s.data, 5, 5);
            fill(inout s.data, 9, 2);
            for i in 0usize..3 { bytes_push(inout s.data, cast<u8>(i)); }
        }
    "#;
    let ir = program(src);
    for cc in compilers() {
        let dir = TempDir::new("bytes-fill");
        let bundle = build(&ir, dir.path(), cc, "-O2", &[]).unwrap();
        let run = run_cell(&bundle.binary, false, &["--ticks".into(), "1".into()]);
        assert_eq!(run.json["status"], "running", "{cc}: {} {}", run.json, run.stderr);
        assert_eq!(run.json["state"]["data"]["len"], 8197);
        assert_eq!(run.json["state"]["data"]["hex"], format!("{}{}000102", "a5".repeat(4097), "5a".repeat(4097)));

        let limited = run_cell(&bundle.binary, false, &["--ticks".into(), "1".into(), "--mem-limit".into(), "48".into()]);
        assert_eq!(limited.json["status"], "parked", "{cc}: {} {}", limited.json, limited.stderr);
        assert_eq!(limited.json["trap"]["code"], "TRAP_OOM");
        assert_eq!(limited.json["trap"]["fn"], "fill");
        assert_eq!(limited.json["state"]["data"]["len"], 32);
        assert_eq!(limited.json["state"]["data"]["hex"], "a5".repeat(32));

        let harness = dir.path().join("fill-poll");
        let output = Command::new(cc).args(["-std=c17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror"])
            .arg("-I").arg(repo().join("runtime/include"))
            .arg(repo().join("compiler/crates/zorn-codegen-c/tests/harness/fill_poll.c"))
            .arg("-ldl").arg("-o").arg(&harness).output().unwrap();
        assert!(output.status.success(), "{cc}: {}", String::from_utf8_lossy(&output.stderr));
        let output = Command::new(harness).arg(&bundle.binary).output().unwrap();
        assert!(output.status.success(), "{cc}: {}", String::from_utf8_lossy(&output.stderr));
    }
    let dir = TempDir::new("bytes-fill-asan");
    let bundle = build(&ir, dir.path(), compilers()[0], "-O1", SANITIZE).unwrap();
    let run = run_cell(&bundle.binary, true, &["--ticks".into(), "1".into()]);
    assert_eq!(run.json["status"], "running", "{} {}", run.json, run.stderr);
    assert_eq!(run.json["state"]["data"]["hex"], format!("{}{}000102", "a5".repeat(4097), "5a".repeat(4097)));
    let limited = run_cell(&bundle.binary, true, &["--ticks".into(), "1".into(), "--mem-limit".into(), "48".into()]);
    assert_eq!(limited.json["trap"]["code"], "TRAP_OOM", "{} {}", limited.json, limited.stderr);
    assert_eq!(limited.json["state"]["data"]["hex"], "a5".repeat(32));
}

#[test]
fn matching_owned_payload_enum_rvalue_drops_temporary_without_leaking() {
    let src = r#"
        enum Resp { Ok(Bytes), Empty }
        struct State { seen: u64 }
        cell c { state: State; }
        fn make_resp(n: usize) -> Resp {
            let mut b: Bytes = bytes_new();
            for i in 0usize..n { bytes_push(inout b, 0x41u8); }
            return Resp::Ok(move b);
        }
        fn c.init() -> State { return State { seen: 0 }; }
        fn c.step(inout s: State, dt: f64) -> void {
            for i in 0usize..64 {
                match make_resp(256) {
                    Resp::Ok(_) => { s.seen += 1; }
                    Resp::Empty => {}
                }
            }
        }
    "#;
    let ir = program(src);
    for cc in compilers() {
        let dir = TempDir::new("match-rvalue-drop");
        let bundle = build(&ir, dir.path(), cc, "-O2", &[]).unwrap();
        // 64 * 256 = 16 KiB if leaked; a 2 KiB quota proves every iteration drops its temporary.
        let run = run_cell(&bundle.binary, false, &["--ticks".into(), "1".into(), "--mem-limit".into(), "2048".into()]);
        assert_eq!(run.json["status"], "running", "{cc}: {} {}", run.json, run.stderr);
        assert_eq!(run.json["state"]["seen"], 64);
        assert_eq!(run.json["domain_blocks"], 1, "{cc}: leaked temporary bytes: {}", run.json);
    }
    let dir = TempDir::new("match-rvalue-drop-asan");
    let bundle = build(&ir, dir.path(), compilers()[0], "-O1", SANITIZE).unwrap();
    let run = run_cell(&bundle.binary, true, &["--ticks".into(), "1".into(), "--mem-limit".into(), "2048".into()]);
    assert_eq!(run.json["status"], "running", "{} {}", run.json, run.stderr);
    assert_eq!(run.json["state"]["seen"], 64);
    assert_eq!(run.json["domain_blocks"], 1, "leaked temporary bytes under ASan: {}", run.json);
}
