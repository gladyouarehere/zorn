mod common;

use std::fmt::Write;
use std::fs;
use std::path::Path;
use std::process::Command;

use zorn_ir::Manifest;
use common::{TempDir, build, compilers, program, repo};

const CELL: &str = r#"
extern "C" fn zorn_clock_now_ns() caps [clock] -> u64;
extern "C" fn zorn_log_str(in text: str) caps [log] -> void;

enum Phase { Zebra, Amber, Blue }
struct State { ticks: u8, value: u64, maybe: Option<u64>, phase: Phase, samples: Arena<u64> }

cell counter {
    state: State;
    caps: [clock, log];
    invariant: state.ticks <= 3;
    invariant: state.value > 0;
}

fn counter.init() -> State {
    let mut samples: Arena<u64> = arena_new();
    arena_alloc(inout samples, 9);
    return State { ticks: 0, value: 1, maybe: Some(17), phase: Phase::Amber, samples: move samples };
}

fn counter.step(inout s: State, dt: f64) caps [clock, log] -> void {
    s.ticks += 1;
    s.value += zorn_clock_now_ns() + cast<u64>(dt);
    if dt < 2.0 {
        zorn_log_str(in "a\0b");
    } else {
        zorn_log_str(in "x\0yz");
    }
    if s.ticks == 3 && dt < 2.0 {
        let divisor = cast<u64>(s.ticks - 3);
        s.value = s.value / divisor;
        assert false;
    }
}
"#;

const DESTROY: &str = r#"
fn counter.destroy(inout s: State) -> void {
    s.value = 42;
}
"#;

fn expected_tables(m: &Manifest) -> String {
    let mut types: Vec<_> = m.types.iter().collect();
    types.sort_unstable_by(|(_, a), (_, b)| a.name.cmp(&b.name));
    let index = |name: &str| types.binary_search_by(|(_, t)| t.name.as_str().cmp(name)).unwrap();

    let mut out = String::new();
    writeln!(out, "{} {} {} {}", m.abi_version, m.cell_name, m.ir_hash, m.state_type_hash).unwrap();
    writeln!(out, "{} {} {} {} {} {}", types.len(), index(&m.state_type), m.trap_site_count.unwrap(),
        m.imports.len(), m.caps.len(), m.invariants.len()).unwrap();
    writeln!(out, "{} {} {}", m.state_type, m.state_size, m.state_align).unwrap();
    for (i, (hash, t)) in types.iter().enumerate() {
        let kind = if t.kind == "primitive" { &t.name } else { &t.kind };
        writeln!(out, "type {i} {} {hash} {kind} {} {} {}", t.name, t.size, t.align, u32::from(t.copy)).unwrap();
        if t.kind == "struct" {
            writeln!(out, "fields {}", t.fields.len()).unwrap();
            for f in &t.fields {
                writeln!(out, "{} {} {}", f.name, index(&f.ty), f.offset).unwrap();
            }
        } else if t.kind == "enum" {
            writeln!(out, "variants {}", t.variants.len()).unwrap();
            for v in &t.variants {
                writeln!(out, "{v}").unwrap();
            }
        }
        if let Some(elem) = &t.elem {
            writeln!(out, "elem {}", index(elem)).unwrap();
        }
        if let Some(offset) = t.payload_offset {
            writeln!(out, "payload {offset}").unwrap();
        }
        if let Some(count) = t.count {
            writeln!(out, "length {count}").unwrap();
        }
    }
    for i in &m.imports {
        writeln!(out, "{}\t{}\t{}", i.name, i.sig, i.cap.as_deref().unwrap_or("-")).unwrap();
    }
    for cap in &m.caps {
        writeln!(out, "{cap}").unwrap();
    }
    for i in &m.invariants {
        writeln!(out, "{} {}", i.index, i.expr).unwrap();
    }
    out
}

fn run_probe(case: &str) {
    let ir = if case == "with-destroy" { program(&[CELL, DESTROY].concat()) } else { program(CELL) };
    let runtime = repo().join("runtime");
    let compilers = compilers();
    assert!(!compilers.is_empty(), "the descriptor probe needs gcc or clang");
    for cc in compilers {
        let dir = TempDir::new(case);
        let bundle = build(&ir, dir.path(), cc, "-O2", &[])
            .unwrap_or_else(|e| panic!("{cc}: {e}: {}", e.details));
        let probe = dir.path().join("descriptor");
        let mut cmd = Command::new(cc);
        cmd.args(["-std=c17", "-Wall", "-Wextra", "-Wpedantic", "-Werror", "-I"])
            .arg(&bundle.dir)
            .arg("-I").arg(runtime.join("include"))
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/harness/descriptor.c"));
        for src in ["arena", "bytes", "domain", "reflect", "json"] {
            cmd.arg(runtime.join(format!("src/{src}.c")));
        }
        let output = cmd.arg(bundle.binary.canonicalize().unwrap())
            .arg("-lm").arg("-o").arg(&probe).output().unwrap();
        assert!(output.status.success(), "{cc}: {}", String::from_utf8_lossy(&output.stderr));
        let output = Command::new(probe).arg(case).output().unwrap();
        assert!(output.status.success(), "{cc} {case}: {}: {}", output.status, String::from_utf8_lossy(&output.stderr));
        if case == "tables" {
            let disk = fs::read(bundle.dir.join("manifest.json")).unwrap();
            let manifest = zorn_ir::parse_manifest(&disk).unwrap();
            let ir = zorn_ir::parse(&fs::read(bundle.dir.join("ir.json")).unwrap()).unwrap();
            let from_ir = zorn_ir::finalize(&ir, None).unwrap().manifest;
            assert_eq!(manifest.types, from_ir.types, "{cc}: manifest layouts differ from IR");
            assert!(manifest.base_ir_hash.is_none() && manifest.migration.is_none());

            let stdout = std::str::from_utf8(&output.stdout).unwrap();
            let (embedded, tables) = stdout.split_once('\n').unwrap();
            assert_eq!(embedded.as_bytes(), zorn_ir::emit_embedded_manifest(&manifest).unwrap().as_slice());
            assert_eq!(tables, expected_tables(&manifest), "{cc}: loaded descriptor differs from manifest");
        }
    }
}

#[test]
fn descriptor_invariants_and_counted_string_import_work_in_two_contexts() {
    run_probe("abi");
}

#[test]
fn padded_state_and_interleaved_contexts_preserve_determinism() {
    run_probe("determinism");
}

#[test]
fn generated_descriptor_returns_first_failed_invariant() {
    run_probe("invariants");
}

#[test]
fn generated_descriptor_tables_match_ir_and_fresh_manifest() {
    run_probe("tables");
}

#[test]
fn generated_descriptor_destroy_hook_tracks_declaration() {
    run_probe("without-destroy");
    run_probe("with-destroy");
}
