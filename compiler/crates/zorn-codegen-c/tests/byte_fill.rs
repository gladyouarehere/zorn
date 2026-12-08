mod common;

use std::process::Command;

use zorn_check::Platform;
use zorn_codegen_c::{GenOptions, generate};
use common::*;

fn fill_program(range: &str, value: &str) -> String {
    format!(r#"
        struct State {{ data: Bytes }}
        cell c {{ state: State; }}
        fn fill(inout b: Bytes, lo: usize, hi: usize) -> void {{
            for i in {range} {{ bytes_push(inout b, {value}); }}
        }}
        fn c.init() -> State {{ return State {{ data: bytes_new() }}; }}
        fn c.step(inout s: State, dt: f64) -> void {{ fill(inout s.data, 0, 4097); }}
    "#)
}

fn function_body<'a>(c: &'a str, name: &str) -> &'a str {
    let start = c.find(&format!("/* fn {name}(")).unwrap();
    let c = &c[start..];
    let c = &c[c.find("\n{\n").unwrap()..];
    &c[..c.find("\n}\n").unwrap()]
}

#[test]
fn constant_byte_fill_uses_bulk_code_at_the_threshold_and_chunk_boundary() {
    let cases = [
        ("0usize..0", "0xa5u8", false, false),
        ("9usize..2", "0xa5u8", false, false),
        ("0usize..15", "0xa5u8", false, false),
        ("0usize..16", "0xa5u8", true, false),
        ("7usize..23", "0xa5u8", true, false),
        ("0usize..4095", "0xa5u8", true, false),
        ("0usize..4096", "0xa5u8", true, false),
        ("0..4096usize", "0", true, false),
        ("0..4096", "0xa5u8", true, false),
        ("-100i64..3996i64", "0xa5u8", true, false),
        ("239u8..255u8", "0xa5u8", true, false),
        ("0usize..4097", "0xa5u8", true, true),
        ("lo..hi", "0xa5u8", true, true),
        ("0u32..4096", "0xa5u8", true, false),
        ("0i64..4097", "0xa5u8", false, true),
        ("0usize..4096", "cast<u8>(i % 251usize)", false, false),
    ];
    for (range, value, bulk, chunked) in cases {
        let ir = program(&fill_program(range, value));
        let generated = generate(&ir, &GenOptions {
            platform: Platform::base(), lineage: None, triple: "x86_64-unknown-linux-gnu",
        }).unwrap();
        let body = function_body(&generated.c_source, "fill");
        assert_eq!(body.contains("zorn_bytes_fill_chunk("), bulk, "{range}: {body}");
        assert_eq!(body.contains("zorn_bytes_push("), !bulk, "{range}: {body}");
        // The loop is the first statement, so a short loop shares the entry poll (DESIGN.md §7.4).
        // A chunked loop keeps its own poll for the later chunks.
        let entry_shared = "/* zorn_entry_safepoint_for_counted_loop */";
        assert_eq!(body.matches("zorn_safepoint(").count(), if chunked { 2 } else { 1 }, "{range}: {body}");
        assert_eq!(body.contains(entry_shared), !chunked, "{range}: {body}");
        if bulk && !chunked {
            assert!(!body.contains("for (;;)"), "short fills need only one poll: {body}");
            assert!(!body.contains("zorn_strip_end_"), "{range}: {body}");
            assert!(body.find(entry_shared).unwrap() < body.find("zorn_bytes_fill_chunk(").unwrap(),
                "the shared entry poll must precede the fill: {body}");
        } else if chunked {
            assert!(body.contains("zorn_strip_end_") && body.contains(", 4096u)"), "{range}: {body}");
        }
    }
}

#[test]
fn short_byte_fill_matches_pushes_at_each_growth_failure() {
    let source = r#"
        struct State { data: Bytes }
        cell c { state: State; }
        fn fill(inout b: Bytes) -> void {
            for i in RANGE { bytes_push(inout b, BYTE); }
        }
        fn c.init() -> State { return State { data: bytes_new() }; }
        fn c.step(inout s: State, dt: f64) -> void {
            bytes_push(inout s.data, 0x11u8);
            bytes_push(inout s.data, 0x22u8);
            bytes_push(inout s.data, 0x33u8);
            fill(inout s.data);
        }
    "#;
    let ccs = compilers();
    assert!(!ccs.is_empty(), "a C compiler is required");
    for cc in ccs {
        for range in ["0..4096", "-100i64..3996i64", "0usize..4096"] {
            let mut results = Vec::new();
            // A cast keeps the reference loop on the ordinary per-byte lowering path.
            for value in ["0x5au8", "cast<u8>(0x5au8)"] {
                let ir = program(&source.replace("BYTE", value).replace("RANGE", range));
                let dir = TempDir::new("short-bytes-fill");
                let bundle = build(&ir, dir.path(), cc, "-O2", &[]).unwrap();
                let body = function_body(&bundle.generated.c_source, "fill");
                assert_eq!(body.contains("zorn_bytes_fill_chunk("), value == "0x5au8", "{body}");
                let site = bundle.generated.trap_sites.iter()
                    .find(|s| s.func == "fill" && s.what.starts_with("bytes_push(")).unwrap();
                let mut observed = Vec::new();
                for (limit, len) in [(Some(32), 16), (Some(48), 32), (Some(80), 64),
                    (Some(144), 128), (Some(272), 256), (Some(528), 512),
                    (Some(1040), 1024), (Some(2064), 2048), (Some(4112), 4096), (None, 4099)] {
                    let mut args = vec!["--ticks".into(), "1".into()];
                    if let Some(limit) = limit { args.extend(["--mem-limit".into(), limit.to_string()]); }
                    let run = run_cell(&bundle.binary, false, &args);
                    let json = &run.json;
                    assert_eq!(json["state"]["data"]["len"], len, "{cc}: {json} {}", run.stderr);
                    assert_eq!(json["state"]["data"]["hex"], format!("112233{}", "5a".repeat(len - 3)));
                    if limit.is_some() {
                        assert_eq!(json["status"], "parked", "{cc}: {json}");
                        assert_eq!(json["trap"]["code"], "TRAP_OOM");
                        assert_eq!(json["trap"]["fn"], "fill");
                        assert_eq!(json["trap"]["what"], site.what);
                        assert_eq!(json["trap"]["line"], site.line);
                        assert_eq!(json["trap"]["col"], site.col);
                    } else {
                        assert_eq!(json["status"], "running", "{cc}: {json}");
                    }
                    observed.push(json["state"]["data"].clone());
                }
                results.push(observed);
            }
            assert_eq!(results[0], results[1], "{cc} {range}: bulk fill and pushes differ");
        }
    }

    // Instrument the generated helper as well as the host for both success and OOM.
    let ir = program(&source.replace("BYTE", "0x5au8").replace("RANGE", "0..4096"));
    let dir = TempDir::new("short-bytes-fill-asan");
    let bundle = build(&ir, dir.path(), compilers()[0], "-O1", SANITIZE).unwrap();
    for (limit, len, status) in [(Some(48), 32, "parked"), (None, 4099, "running")] {
        let mut args = vec!["--ticks".into(), "1".into()];
        if let Some(limit) = limit { args.extend(["--mem-limit".into(), limit.to_string()]); }
        let run = run_cell(&bundle.binary, true, &args);
        assert_eq!(run.json["status"], status, "{} {}", run.json, run.stderr);
        assert_eq!(run.json["state"]["data"]["hex"], format!("112233{}", "5a".repeat(len - 3)));
        if limit.is_some() { assert_eq!(run.json["trap"]["code"], "TRAP_OOM"); }
    }
}

#[test]
fn short_byte_fill_polls_once_before_filling() {
    let ir = program(r#"
        struct State { data: Bytes }
        cell c { state: State; }
        fn fill(inout b: Bytes) -> void {
            for i in 0usize..4096 { bytes_push(inout b, 0xa5u8); }
        }
        fn c.init() -> State { return State { data: bytes_new() }; }
        fn c.step(inout s: State, dt: f64) -> void {
            fill(inout s.data);
            for i in 0usize..16 { bytes_push(inout s.data, 0x5au8); }
        }
    "#);
    for cc in compilers() {
        let dir = TempDir::new("short-bytes-poll");
        let bundle = build(&ir, dir.path(), cc, "-O2", &[]).unwrap();
        let harness = dir.path().join("fill-poll");
        let output = Command::new(cc).args(["-std=c17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror"])
            .arg("-I").arg(repo().join("runtime/include"))
            .arg(repo().join("compiler/crates/zorn-codegen-c/tests/harness/fill_poll.c"))
            .arg("-ldl").arg("-o").arg(&harness).output().unwrap();
        assert!(output.status.success(), "{cc}: {}", String::from_utf8_lossy(&output.stderr));
        let output = Command::new(harness).arg(&bundle.binary).output().unwrap();
        assert!(output.status.success(), "{cc}: {}", String::from_utf8_lossy(&output.stderr));
    }
}
