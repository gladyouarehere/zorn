//! Shared helpers of the zorn-codegen-c integration tests: compile `.zorn` text, build bundles,
//! build and run the mini host.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use zorn_check::{Options, Platform};
use zorn_codegen_c::{BuildOptions, BundleReport, CodegenError, StackPolicy};
use zorn_ir::ProgramIr;
use serde_json::Value;

pub fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").canonicalize().unwrap()
}

/// A private directory under the target directory (an ignored path), removed on drop.
pub struct TempDir(pub PathBuf);

static NEXT: AtomicU64 = AtomicU64::new(0);

impl TempDir {
    pub fn new(tag: &str) -> Self {
        let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join("zorn-codegen-tests");
        std::fs::create_dir_all(&base).unwrap();
        let dir = base.join(format!("{tag}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    pub fn path(&self) -> &Path { &self.0 }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        if std::env::var_os("ZORN_KEEP_TEST_DIRS").is_none() { let _ = std::fs::remove_dir_all(&self.0); }
    }
}

/// Parses, lowers and checks a complete program; panics on any error.
pub fn program(source: &str) -> ProgramIr {
    let (ast, diags) = zorn_syntax::parse_program(source, "test.zorn");
    assert!(diags.iter().all(|d| d.severity != zorn_syntax::diag::Severity::Error), "parse: {diags:?}");
    let (mut ir, diags) = zorn_ir::lower(ast.expect("program"));
    assert!(diags.iter().all(|d| d.severity != zorn_syntax::diag::Severity::Error), "lower: {diags:?}");
    let diags = zorn_check::check_program(&mut ir, Platform::base(), &Options { warnings: false });
    assert!(diags.iter().all(|d| d.severity != zorn_syntax::diag::Severity::Error), "check: {diags:?}");
    ir
}

pub fn have(tool: &str) -> bool {
    Command::new(tool).arg("--version").output().is_ok_and(|o| o.status.success())
}

/// The C compilers available on this machine, among gcc and clang.
pub fn compilers() -> Vec<&'static str> {
    ["gcc", "clang"].into_iter().filter(|c| have(c)).collect()
}

pub fn build(ir: &ProgramIr, dir: &Path, cc: &str, opt: &str, extra: &[&str]) -> Result<BundleReport, CodegenError> {
    let opts = BuildOptions {
        cc: Some(cc.into()),
        opt: opt.into(),
        extra_cflags: extra.iter().map(|s| s.to_string()).collect(),
        stack: if extra.is_empty() { StackPolicy::Qualify } else { StackPolicy::Unqualified },
        lineage: None,
    };
    zorn_codegen_c::build_bundle(ir, Platform::base(), dir, &opts)
}

pub const SANITIZE: &[&str] = &["-fsanitize=address,undefined", "-fno-sanitize-recover=all", "-fno-omit-frame-pointer"];

/// The mini host, built once per test process with each requested configuration.
pub fn mini_host(sanitize: bool) -> PathBuf {
    static PLAIN: OnceLock<PathBuf> = OnceLock::new();
    static ASAN: OnceLock<PathBuf> = OnceLock::new();
    let cell = if sanitize { &ASAN } else { &PLAIN };
    cell.get_or_init(|| {
        let root = repo();
        // Built under a private name, then renamed over a fixed one: concurrent test processes
        // never see a partial binary, and nothing accumulates.
        let tmp_dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
        let name = if sanitize { "mini_host-asan" } else { "mini_host" };
        let out = tmp_dir.join(format!("{name}.{}", std::process::id()));
        let fixed = tmp_dir.join(name);
        let mut cmd = Command::new("cc");
        cmd.args(["-std=c17", "-O1", "-g", "-Wall", "-Wextra", "-Wpedantic", "-Werror"]);
        if sanitize { cmd.args(SANITIZE); }
        cmd.arg("-I").arg(root.join("runtime/include"));
        cmd.arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/harness/mini_host.c"));
        for src in ["guard", "domain", "arena", "bytes", "reflect", "json", "platform", "resource", "host", "capture"] {
            cmd.arg(root.join(format!("runtime/src/{src}.c")));
        }
        cmd.arg(root.join("providers/event/event.c"));
        cmd.args(["-o"]).arg(&out).args(["-pthread", "-ldl", "-lm"]);
        let o = cmd.output().expect("run cc");
        assert!(o.status.success(), "mini_host build failed:\n{}", String::from_utf8_lossy(&o.stderr));
        std::fs::rename(&out, &fixed).unwrap();
        fixed
    }).clone()
}

pub struct Run {
    pub json: Value,
    pub stderr: String,
    pub code: Option<i32>,
}

pub fn run_cell(so: &Path, sanitize: bool, args: &[String]) -> Run {
    let mut cmd = Command::new(mini_host(sanitize));
    cmd.arg(so).args(args);
    if sanitize {
        cmd.env("ASAN_OPTIONS", "detect_leaks=1:abort_on_error=0:exitcode=86");
        cmd.env("UBSAN_OPTIONS", "halt_on_error=1:print_stacktrace=1:exitcode=87");
    }
    let o = cmd.output().expect("run mini_host");
    let stdout = String::from_utf8_lossy(&o.stdout).to_string();
    let stderr = String::from_utf8_lossy(&o.stderr).to_string();
    let json = stdout.lines().last().and_then(|l| serde_json::from_str(l).ok()).unwrap_or(Value::Null);
    Run { json, stderr, code: o.status.code() }
}

/// `actual` contains `expected`: objects recursively by key subset, arrays and scalars exactly;
/// integer and float spellings may match, but only at the same numeric value.
pub fn subset(expected: &Value, actual: &Value) -> bool {
    match (expected, actual) {
        (Value::Object(e), Value::Object(a)) => e.iter().all(|(k, v)| a.get(k).is_some_and(|x| subset(v, x))),
        (Value::Array(e), Value::Array(a)) => e.len() == a.len() && e.iter().zip(a).all(|(x, y)| subset(x, y)),
        (Value::Number(e), Value::Number(a)) if e.is_f64() != a.is_f64() => {
            let (float, integer) = if e.is_f64() { (e, a) } else { (a, e) };
            let f = float.as_f64().unwrap();
            // i128 covers every JSON i64/u64; an out-of-range float saturates outside both.
            f.fract() == 0.0 && Some(f as i128) == integer.as_i128()
        }
        _ => expected == actual,
    }
}
