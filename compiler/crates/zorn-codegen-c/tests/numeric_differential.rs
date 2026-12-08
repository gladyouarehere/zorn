//! DESIGN §§4.7–4.8: compare real step results and source-level traps with exact arithmetic.
mod common;

use common::*;
use std::process::Command;

fn integer_oracle() -> Command {
    let mut cmd = Command::new("python3");
    cmd.arg("-I").arg(repo().join("compiler/crates/zorn-codegen-c/tests/numeric_differential/oracle.py"));
    cmd
}

fn integer_source(ty: &str) -> String {
    let output = integer_oracle().arg(ty).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn compiled_integers_match_exact_arithmetic() {
    let host = mini_host(false);
    let ccs = compilers();
    assert!(!ccs.is_empty(), "need gcc or clang");
    for ty in ["i8", "u8", "i16", "u16", "i32", "u32", "i64", "u64", "usize"] {
        let source = integer_source(ty);
        let ir = program(&source);
        for cc in &ccs {
            for opt in ["-O0", "-O2"] {
                let dir = TempDir::new("numeric");
                let bundle = build(&ir, dir.path(), cc, opt, &[])
                    .unwrap_or_else(|e| panic!("{ty} {cc} {opt}: {e}: {}\n{source}", e.details));
                let toolchain = format!("{} {} {opt}", bundle.profile.identity(), bundle.profile.target.triple);
                let output = integer_oracle().arg(ty).arg(&host).arg(bundle.binary)
                    .arg(&toolchain).output().unwrap();
                assert!(output.status.success(), "{ty} {toolchain}: {}\n{source}",
                    String::from_utf8_lossy(&output.stderr));
            }
        }
    }
}

#[test]
fn integer_differential_rejects_wrong_expectation() {
    let cc = compilers().into_iter().next().expect("need gcc or clang");
    let dir = TempDir::new("numeric-negative-control");
    let source = integer_source("i8");
    let bundle = build(&program(&source), dir.path(), cc, "-O0", &[])
        .unwrap_or_else(|e| panic!("{cc} -O0: {e}: {}", e.details));
    let toolchain = format!("{} {} -O0", bundle.profile.identity(), bundle.profile.target.triple);
    let output = integer_oracle().arg("i8").arg(mini_host(false)).arg(bundle.binary)
        .arg(&toolchain).arg("--wrong-first").output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains(&format!("{toolchain} i8 seed=")), "{stderr}");
    assert!(stderr.contains("a + b, row=0, input=(0, 0, 0): expected 1, actual 0"), "{stderr}");
}

#[test]
fn compiled_floats_preserve_ieee_bits_without_contraction() {
    let ir = program(include_str!("numeric_differential/float_precision.zorn"));
    let dir = TempDir::new("float-bits");
    let reader = dir.path().join("float_bits");
    let output = Command::new("cc")
        .args(["-std=c17", "-Wall", "-Wextra", "-Wpedantic", "-Werror", "-I"])
        .arg(repo().join("runtime/include"))
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/numeric_differential/float_bits.c"))
        .arg("-o").arg(&reader).arg("-ldl").output().unwrap();
    assert!(output.status.success(), "float bit reader build: {}", String::from_utf8_lossy(&output.stderr));

    let expected = concat!(
        "above_one=3f800001\n",
        "below_one=3f7ffffe\n",
        "unfused=00000000\n",
        "tie_down=4b800000\n",
        "tie_up=4b800002\n",
        "narrow_zero=80000000\n",
        "wide_zero=8000000000000000\n",
        "reciprocal=fff0000000000000\n",
    );
    let ccs = compilers();
    assert!(!ccs.is_empty(), "need gcc or clang");
    for cc in ccs {
        // Let optimized compilation use hardware FMA where supported, so the no-contraction
        // assertion does not depend on the default architecture lacking fused instructions.
        for (opt, extra) in [("-O0", &[][..]), ("-O2", &["-march=native"][..])] {
            let bundle_dir = TempDir::new("float-bundle");
            let bundle = build(&ir, bundle_dir.path(), cc, opt, extra)
                .unwrap_or_else(|e| panic!("{cc} {opt}: {e}: {}", e.details));
            let toolchain = format!("{} {} {opt} {extra:?}", bundle.profile.identity(), bundle.profile.target.triple);
            let output = Command::new(&reader).arg(bundle.binary).output().unwrap();
            assert!(output.status.success(), "{toolchain}: {}: {}", output.status, String::from_utf8_lossy(&output.stderr));
            assert_eq!(String::from_utf8(output.stdout).unwrap(), expected, "{toolchain}");
        }
    }
}
