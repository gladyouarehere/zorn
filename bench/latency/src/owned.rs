//! Mixed owned-state live-update measurements against the production host.
//! See ../OWNED.md for the boundaries of each reported interval.
mod host;
mod pipeline;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use host::{Env, Host};
use pipeline::{Built, Prog, ms_since};
use serde_json::{Value, json};

const TEMPLATE: &str = include_str!("../owned.al.tmpl");
const GRANTS: &[&str] = &["clock"];
const TIMEOUT: u64 = 300_000;
const DEADLINE: u64 = 60_000;
const TICK_MS: u64 = 16;

#[derive(Clone, Copy)]
struct Size { name: &'static str, bytes: u64 }
const SIZES: [Size; 4] = [
    Size { name: "1KiB", bytes: 1 << 10 },
    Size { name: "1MiB", bytes: 1 << 20 },
    Size { name: "16MiB", bytes: 16 << 20 },
    Size { name: "100MiB", bytes: 100 << 20 },
];

impl Size {
    fn raw(self) -> u64 { self.bytes / 2 }
    fn values(self) -> u64 { self.bytes / 4 / 8 }
    fn nodes(self) -> u64 { self.bytes / 4 / 32 }
    fn source(self) -> String {
        TEMPLATE.replace("{{RAW}}", &self.raw().to_string())
            .replace("{{RAW_LAST}}", &(self.raw() - 1).to_string())
            .replace("{{LAST_BYTE}}", &((self.raw() - 1) % 256).to_string())
            .replace("{{VALUES}}", &self.values().to_string())
            .replace("{{VALUES_LAST}}", &(self.values() - 1).to_string())
            .replace("{{N}}", &self.nodes().to_string())
    }
}

struct Opts { runs: usize, quick: bool, agentlang: PathBuf, host: PathBuf, helper: PathBuf }

fn args() -> Result<Opts, String> {
    let mut runs = 5;
    let mut quick = false;
    let mut agentlang = std::env::var_os("AGENTLANG").map(PathBuf::from);
    let mut host = std::env::var_os("AGENTLANG_HOST").map(PathBuf::from);
    let mut helper = std::env::var_os("AL_OWNED_HOST").map(PathBuf::from);
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut next = || it.next().ok_or_else(|| format!("{arg} requires a value"));
        match arg.as_str() {
            "--quick" => quick = true,
            "--runs" => runs = next()?.parse().map_err(|_| "invalid --runs")?,
            "--agentlang" => agentlang = Some(next()?.into()),
            "--host" => host = Some(next()?.into()),
            "--helper" => helper = Some(next()?.into()),
            _ => return Err(format!("unknown argument {arg}")),
        }
    }
    if !(1..=10_000).contains(&runs) { return Err("--runs must be between 1 and 10000".into()); }
    let path = |v: Option<PathBuf>, flag| -> Result<PathBuf, String> {
        let p = v.ok_or_else(|| format!("{flag} is required"))?;
        std::fs::canonicalize(&p).map_err(|e| format!("{}: {e}", p.display()))
    };
    Ok(Opts { runs, quick, agentlang: path(agentlang, "--agentlang")?, host: path(host, "--host")?,
        helper: path(helper, "--helper")? })
}

fn stats(samples: &[f64]) -> Value {
    assert!(!samples.is_empty());
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let percentile = |p: f64| sorted[((p * sorted.len() as f64).ceil() as usize).max(1) - 1];
    json!({"p50": percentile(0.50), "p95": percentile(0.95), "max": sorted[sorted.len() - 1]})
}

struct Program { bundle: PathBuf, so: PathBuf, initial: Prog, size: Size }
fn program(env: &Env, size: Size) -> Result<Program, String> {
    let (initial, checked) = pipeline::program_with_textmap(&size.source(), size.name)?;
    let bundle = pipeline::program_bundle(&checked, &env.new_dir("owned-bundle-")?)?;
    let files = std::fs::read_dir(&bundle).map_err(|e| e.to_string())?;
    let mut so = files.filter_map(Result::ok).map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "so"));
    let binary = so.next().ok_or("bundle has no cell .so")?;
    if so.next().is_some() { return Err("bundle contains more than one .so".into()); }
    Ok(Program { bundle, so: binary, initial, size })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind { Code, Migrate }
impl Kind { fn name(self) -> &'static str { if self == Kind::Code { "code_only" } else { "migrating" } } }

struct Live { prog: Prog, nodes: u64, generation: u64, has_e: bool, alt: bool }
impl Live {
    fn new(p: &Program) -> Self {
        Self { prog: p.initial.clone(), nodes: p.size.nodes(), generation: 1, has_e: false, alt: false }
    }
    fn step(&self, trap: bool) -> String {
        let tick = if self.alt { "s.tick + 1" } else { "1 + s.tick" };
        let trap = if trap { "assert false;" } else { "" };
        format!("fn bstate.step(inout s: S, dt: f64) caps [clock] -> void {{\n\
            let now = al_clock_now_ns();\n\
            if s.last_ns != 0 && now > s.last_ns {{\n\
                let gap = now - s.last_ns; if gap > s.max_gap_ns {{ s.max_gap_ns = gap; }}\n\
            }}\n\
            s.last_ns = now; s.tick = {tick}; {trap}\n}}")
    }
    fn patch(&self, kind: Kind, trap: bool) -> Result<String, String> {
        let base = self.prog.ir_hash();
        if kind == Kind::Code { return Ok(format!("patch bstate base #{base} {{ {} }}", self.step(trap))); }
        let hash = self.prog.type_hash("P")?;
        let (fields, convert, extra) = if self.has_e {
            ("a: u64, b: u64, c: u64, d: u64", "P { a: old.a, b: old.b, c: old.c, d: old.d }", "")
        } else {
            ("a: u64, b: u64, c: u64, d: u64, e: u64", "P { e: 0u64, ..old }", ", e: 0u64")
        };
        let n = self.nodes;
        Ok(format!("patch bstate base #{base} {{\n\
            struct P {{ {fields} }}\n\
            migrate P#{hash} -> P (old) {{ return {convert}; }}\n\
            fn make_ps() -> Arena<P> {{ let mut ps: Arena<P> = arena_new();\n\
                for i in 0u64..{n}u64 {{ arena_alloc(inout ps, P {{ a: i, b: i, c: i, d: i{extra} }}); }}\n\
                return move ps; }}\n}}"))
    }
    fn advance(&mut self, kind: Kind, built: &Built, generation: u64) {
        self.prog = built.merged.clone();
        self.generation = generation;
        if kind == Kind::Code { self.alt = !self.alt; } else { self.has_e = !self.has_e; }
    }
}

fn build(env: &Env, live: &Live, kind: Kind, trap: bool, triple: &str) -> Result<Built, String> {
    let b = pipeline::build_patch(&live.prog, &GRANTS.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        &live.patch(kind, trap)?, triple, &env.new_dir("owned-patch-")?)?;
    if b.migrates != (kind == Kind::Migrate) { return Err("wrong migration plan".into()); }
    Ok(b)
}

fn submit(host: &mut Host, live: &mut Live, b: &Built, kind: Kind, snapshot: &str, probation: u64) -> Result<f64, String> {
    let t = Instant::now();
    let r = host.call_t("patch", json!({"so_path": b.so, "ir_hash": b.ir_hash, "base_ir_hash": b.base_ir_hash,
        "snapshot": snapshot, "probation_ticks": probation, "deadline_ms": DEADLINE, "grant": []}), Some(TIMEOUT))?;
    let elapsed = ms_since(t);
    let generation = r["new_gen"].as_u64().ok_or("patch: missing new_gen")?;
    if r["old_gen"] != json!(live.generation) || generation <= live.generation ||
        r["migrated"] != json!(kind == Kind::Migrate) || r["probation_ticks"] != json!(probation) {
        return Err(format!("unexpected patch reply: {r}"));
    }
    live.advance(kind, b, generation);
    Ok(elapsed)
}

fn small_values(host: &mut Host) -> Result<Vec<Value>, String> {
    ["chunk.label", "chunk.lines", "message", "counts"].iter().map(|path| {
        Ok(host.call("state", json!({"path": path}))?["value"].clone())
    }).collect()
}

fn check(host: &mut Host, live: &Live, expected: &[Value]) -> Result<(), String> {
    let info = host.call("inspect", json!({"brief": true}))?;
    if info["generation"] != json!(live.generation) || info["ir_hash"] != json!(live.prog.ir_hash()) {
        return Err(format!("unexpected active generation: {info}"));
    }
    if small_values(host)? != expected { return Err("owned state changed across a patch".into()); }
    for offset in [0, live.nodes - 1] {
        let r = host.call("state", json!({"path": "ps", "offset": offset, "limit": 1}))?;
        let items = r["value"]["items"].as_array().ok_or("missing arena items")?;
        let mut want = json!({"a": offset, "b": offset, "c": offset, "d": offset});
        if live.has_e { want["e"] = json!(0); }
        if r["value"]["len"] != json!(live.nodes) || items.len() != 1 ||
            items[0]["handle"]["index"] != json!(offset) || items[0]["value"] != want {
            return Err(format!("arena changed at {offset}: {r}"));
        }
    }
    Ok(())
}

fn start(env: &Env, p: &Program, paused: bool) -> Result<(Host, Live, Vec<Value>), String> {
    let flags = if paused { vec!["--paused".to_owned()] } else { vec!["--tick-ms".into(), TICK_MS.to_string()] };
    let (mut host, _) = env.start(&p.bundle, &flags)?;
    let live = Live::new(p);
    let expected = small_values(&mut host)?;
    check(&mut host, &live, &expected)?;
    Ok((host, live, expected))
}

fn micros(env: &Env, p: &Program, helper: &Path, runs: usize, triple: &str) -> Result<Value, String> {
    let live = Live::new(p);
    let migration = build(env, &live, Kind::Migrate, false, triple)?;
    let private = env.new_dir("owned-micro-gen-")?;
    let out = Command::new(helper).arg(&p.so).arg(&migration.so).arg(&private).arg(runs.to_string())
        .output().map_err(|e| format!("run owned host: {e}"))?;
    if !out.status.success() { return Err(format!("owned host failed: {}", String::from_utf8_lossy(&out.stderr))); }
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|e| format!("owned host JSON: {e}"))?;
    let sample = |key| -> Result<Vec<f64>, String> {
        let values = v[key].as_array().ok_or_else(|| format!("missing {key}"))?;
        if values.len() != runs { return Err(format!("wrong {key} sample count")); }
        values.iter().map(|x| x.as_u64().map(|n| n as f64 / 1e6).ok_or_else(|| format!("bad {key} sample"))).collect()
    };
    Ok(json!({"clone_ms": stats(&sample("clone_ns")?), "migrate_ms": stats(&sample("migrate_ns")?),
        "commit_ms": stats(&sample("commit_ns")?)}))
}

fn patches(env: &Env, p: &Program, runs: usize, triple: &str) -> Result<Value, String> {
    let (mut host, mut live, expected) = start(env, p, true)?;
    let mut rows = Vec::new();
    for kind in [Kind::Code, Kind::Migrate] {
        let (mut verify, mut codegen, mut compile, mut commit) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for _ in 0..runs {
            let b = build(env, &live, kind, false, triple)?;
            verify.push(b.verify_ms); codegen.push(b.generate_ms); compile.push(b.compile_ms);
            commit.push(submit(&mut host, &mut live, &b, kind, "none", 0)?);
            check(&mut host, &live, &expected)?;
        }
        rows.push(json!({"kind": kind.name(), "verify_ms": stats(&verify), "codegen_ms": stats(&codegen),
            "c_compile_ms": stats(&compile), "submit_to_commit_ms": stats(&commit),
            "no_snapshot_commit_roundtrip_ms": if kind == Kind::Code { stats(&commit) } else { Value::Null }}));
    }
    let b = build(env, &live, Kind::Code, true, triple)?;
    let mut rollback = Vec::new();
    for _ in 0..runs {
        let tick = host.tick()?;
        let t = Instant::now();
        let reply = host.request("patch", json!({"so_path": b.so, "ir_hash": b.ir_hash, "base_ir_hash": b.base_ir_hash,
            "snapshot": "full", "probation_ticks": 1, "deadline_ms": DEADLINE, "grant": []}), Some(TIMEOUT))?;
        rollback.push(ms_since(t));
        if reply["ok"] != json!(false) || reply["error"]["code"] != json!("E_PROBATION_TRAP") ||
            reply["error"]["details"]["rolled_back"] != json!(true) || host.tick()? != tick {
            return Err(format!("probation did not roll back: {reply}"));
        }
        check(&mut host, &live, &expected)?;
    }
    host.stop()?;
    Ok(json!({"patches": rows, "probation_rollback_ms": stats(&rollback)}))
}

fn wait_ticks(host: &mut Host, start: u64, count: u64) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(60);
    while host.tick()? < start + count {
        if Instant::now() > deadline { return Err("host stopped ticking".into()); }
        std::thread::sleep(Duration::from_millis(TICK_MS));
    }
    Ok(())
}

fn pauses(env: &Env, p: &Program, runs: usize, triple: &str) -> Result<Value, String> {
    let (mut host, mut live, expected) = start(env, p, false)?;
    let mut rows = Vec::new();
    for kind in [Kind::Code, Kind::Migrate] {
        let mut gaps = Vec::new();
        for _ in 0..runs {
            let patch = build(env, &live, kind, false, triple)?;
            let reset = pipeline::build_repl_unit(&live.prog, "state.last_ns = 0u64; state.max_gap_ns = 0u64;", true,
                &env.new_dir("owned-reset-")?)?;
            host.call_t("exec", json!({"so_path": reset, "base_ir_hash": live.prog.ir_hash(), "deadline_ms": DEADLINE}), Some(TIMEOUT))?;
            let before = host.tick()?;
            wait_ticks(&mut host, before, 6)?;
            submit(&mut host, &mut live, &patch, kind, "full", 0)?;
            let after = host.tick()?;
            wait_ticks(&mut host, after, 5)?;
            let gap = host.call("state", json!({"path": "max_gap_ns"}))?["value"].as_u64().ok_or("missing tick gap")?;
            if gap == 0 { return Err("tick gap is zero".into()); }
            gaps.push(gap as f64 / 1e6);
            check(&mut host, &live, &expected)?;
        }
        rows.push(json!({"kind": kind.name(), "max_tick_gap_ms": stats(&gaps)}));
    }
    host.stop()?;
    Ok(json!(rows))
}

fn run(env: &Env, opts: &Opts) -> Result<Value, String> {
    let triple = pipeline::triple()?;
    let sizes = if opts.quick { &SIZES[..2] } else { &SIZES[..] };
    let mut rows = Vec::new();
    for &size in sizes {
        eprintln!("owned state {}: build", size.name);
        let p = program(env, size)?;
        eprintln!("owned state {}: clone and migration", size.name);
        let micro = micros(env, &p, &opts.helper, opts.runs, &triple)?;
        eprintln!("owned state {}: patch and rollback", size.name);
        let patch = patches(env, &p, opts.runs, &triple)?;
        eprintln!("owned state {}: tick gaps", size.name);
        let pause = pauses(env, &p, opts.runs, &triple)?;
        rows.push(json!({"state": size.name, "logical_payload_bytes": size.bytes, "raw_bytes": size.raw(),
            "sequence_elements": size.values(), "arena_elements": size.nodes(), "runs": opts.runs,
            "isolated_host": micro, "live_patch": patch, "pause": pause}));
    }
    Ok(json!({"owned_state": rows}))
}

static SIGNALLED: AtomicBool = AtomicBool::new(false);
extern "C" fn on_signal(_: libc::c_int) { SIGNALLED.store(true, Ordering::SeqCst); }

fn stop_on_signal(env: Env) {
    let handler = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
    // The signal handler only stores to an atomic; cleanup runs on a separate thread.
    unsafe { libc::signal(libc::SIGINT, handler); libc::signal(libc::SIGTERM, handler); }
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(50));
        if SIGNALLED.load(Ordering::SeqCst) { env.cleanup(); std::process::exit(130); }
    });
}

fn main() {
    let opts = args().unwrap_or_else(|e| { eprintln!("al-bench-owned: {e}"); std::process::exit(2) });
    let env = Env::new(opts.agentlang.clone(), opts.host.clone(), Path::new("/tmp"))
        .unwrap_or_else(|e| { eprintln!("al-bench-owned: {e}"); std::process::exit(1) });
    stop_on_signal(env.clone());
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&env, &opts)));
    env.cleanup();
    match result {
        Ok(Ok(value)) => println!("{value}"),
        Ok(Err(e)) => { eprintln!("al-bench-owned: {e}"); std::process::exit(1); },
        Err(_) => { eprintln!("al-bench-owned: internal error"); std::process::exit(1); },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_are_nearest_rank_and_include_the_maximum() {
        let samples: Vec<f64> = (1..=100).rev().map(f64::from).collect();
        assert_eq!(stats(&samples), json!({"p50": 50.0, "p95": 95.0, "max": 100.0}));
    }

    #[test]
    fn every_size_composes_the_real_map_and_verifies_a_migration() {
        for size in SIZES {
            let source = size.source();
            assert!(!source.contains("{{"));
            let (prog, _) = pipeline::program_with_textmap(&source, size.name).unwrap();
            let live = Live { prog, nodes: size.nodes(), generation: 1, has_e: false, alt: false };
            let text = live.patch(Kind::Migrate, false).unwrap();
            let granted: Vec<String> = GRANTS.iter().map(|s| s.to_string()).collect();
            let next = pipeline::verify_only(&live.prog, &granted, &text).unwrap();
            assert_ne!(next.type_hash("P").unwrap(), live.prog.type_hash("P").unwrap());
        }
    }
}
