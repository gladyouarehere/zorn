//! `zorn-bench-latency`: patch latency by phase, pause time across a patch, `eval` round trips and
//! checkpoint write/restore time, measured against real `zorn-host` processes (ticket
//! tk-fe5ae0, items 4, 5 and the eval/checkpoint half of 6). Prints exactly one JSON object on
//! stdout; progress goes to stderr. Any wrong result (a patch that does not commit as expected, a
//! tick count that does not continue, state values that change, a restore at the wrong tick) is an
//! error and exits non-zero; timings never fail. See NOTES.md for the method.

mod host;
mod pipeline;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use host::{Env, Host};
use pipeline::{Built, Prog, ms_since};

const USAGE: &str = "usage: zorn-bench-latency [--quick] [--runs N] [--zorn PATH] [--host PATH] [--store-dir DIR]";
const TEMPLATE: &str = include_str!("../../programs/state.zorn.tmpl");
const GRANTED: &[&str] = &["clock"];
const TICK_MS: u64 = 16;
/// Generous patch and probation deadlines, so that a 100 MiB migration is measured, not refused.
const DEADLINE_MS: u64 = 60_000;
const REQUEST_TIMEOUT_MS: u64 = 300_000;
const BUDGET_SUBMIT_MS: f64 = 5.0;
/// Both the code-only submit budget and the pause budget apply to states up to 1 MiB. Above, a
/// full snapshot copies the whole state and is bounded by memory bandwidth (bench/RESULTS.md).
const BUDGET_MAX_STATE_BYTES: u64 = 1 << 20;
/// Ticks of steady stepping before and after a patch in the pause measurement.
const WINDOW_TICKS: u64 = 5;
/// Ticks run before checkpointing, so a restore at tick 0 cannot pass by accident.
const CKPT_TICK: u64 = 7;

#[derive(Clone, Copy)]
struct Size {
    label: &'static str,
    bytes: u64,
    n: u64,
}

const SIZES: [Size; 3] = [
    Size { label: "1KiB", bytes: 1 << 10, n: 32 },
    Size { label: "1MiB", bytes: 1 << 20, n: 32_768 },
    Size { label: "100MiB", bytes: 100 << 20, n: 3_276_800 },
];

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    CodeOnly,
    Migrating,
}

impl Kind {
    fn name(self) -> &'static str { match self { Kind::CodeOnly => "code_only", Kind::Migrating => "migrating" } }
}

struct Opts {
    quick: bool,
    runs: usize,
    zorn: PathBuf,
    host: PathBuf,
    store_base: PathBuf,
}

fn repo() -> PathBuf { Path::new(env!("CARGO_MANIFEST_DIR")).join("../..") }

fn parse_args() -> Result<Opts, String> {
    let mut quick = false;
    let mut runs = None;
    let (mut zorn, mut host, mut store_base) = (None, None, None);
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut value = |name: &str| it.next().ok_or_else(|| format!("{name} needs a value\n{USAGE}"));
        match a.as_str() {
            "--quick" => quick = true,
            "--runs" => runs = Some(value("--runs")?.parse::<usize>().map_err(|e| format!("--runs: {e}"))?),
            "--zorn" => zorn = Some(PathBuf::from(value("--zorn")?)),
            "--host" => host = Some(PathBuf::from(value("--host")?)),
            "--store-dir" => store_base = Some(PathBuf::from(value("--store-dir")?)),
            "-h" | "--help" => { eprintln!("{USAGE}"); std::process::exit(0); }
            _ => return Err(format!("unknown argument {a}\n{USAGE}")),
        }
    }
    let runs = runs.unwrap_or(if quick { 5 } else { 30 });
    if runs == 0 { return Err("--runs must be at least 1".into()); }
    let env_path = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let zorn = zorn.or_else(|| env_path("ZORN")).or_else(|| {
        ["release", "debug"].iter().map(|p| repo().join("compiler/target").join(p).join("zorn")).find(|p| p.is_file())
    }).ok_or("no zorn CLI: pass --zorn or set ZORN")?;
    let host = host.or_else(|| env_path("ZORN_HOST")).unwrap_or_else(|| repo().join("runtime/build/zorn-host"));
    for (what, p) in [("zorn", &zorn), ("zorn-host", &host)] {
        if !p.is_file() { return Err(format!("{what} not found at {}", p.display())); }
    }
    let zorn = std::fs::canonicalize(&zorn).map_err(|e| e.to_string())?;
    let host = std::fs::canonicalize(&host).map_err(|e| e.to_string())?;
    let store_base = store_base.unwrap_or_else(|| PathBuf::from("/var/tmp"));
    Ok(Opts { quick, runs, zorn, host, store_base })
}

fn main() {
    let opts = match parse_args() {
        Ok(o) => o,
        Err(e) => { eprintln!("zorn-bench-latency: {e}"); std::process::exit(2); }
    };
    let env = match Env::new(opts.zorn.clone(), opts.host.clone(), &opts.store_base) {
        Ok(e) => e,
        Err(e) => { eprintln!("zorn-bench-latency: {e}"); std::process::exit(1); }
    };
    stop_on_signal(env.clone());
    let t = Instant::now();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_all(&env, &opts)));
    env.cleanup();
    match result {
        Ok(Ok(v)) => {
            eprintln!("zorn-bench-latency: done in {:.1} s", t.elapsed().as_secs_f64());
            println!("{v}");
        }
        Ok(Err(e)) => { eprintln!("zorn-bench-latency: error: {e}"); std::process::exit(1); }
        Err(_) => { eprintln!("zorn-bench-latency: internal error (panic)"); std::process::exit(1); }
    }
}

static SIGNALLED: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) { SIGNALLED.store(true, Ordering::SeqCst); }

/// SIGINT/SIGTERM: stop every host this run started and remove its directories, then exit 130.
fn stop_on_signal(env: Env) {
    let handler = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
    // SAFETY: the handler only stores to an atomic, which is async-signal-safe.
    unsafe {
        libc::signal(libc::SIGINT, handler);
        libc::signal(libc::SIGTERM, handler);
    }
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(50));
        if SIGNALLED.load(Ordering::SeqCst) {
            eprintln!("zorn-bench-latency: interrupted; stopping hosts");
            env.cleanup();
            std::process::exit(130);
        }
    });
}

// ---------------------------------------------------------------------------------------------
// Statistics

fn round3(x: f64) -> f64 { (x * 1000.0).round() / 1000.0 }

fn median(xs: &[f64]) -> f64 {
    let mut v = xs.to_vec();
    v.sort_by(f64::total_cmp);
    let n = v.len();
    if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 }
}

/// Nearest-rank 95th percentile.
fn p95(xs: &[f64]) -> f64 {
    let mut v = xs.to_vec();
    v.sort_by(f64::total_cmp);
    let rank = ((0.95 * v.len() as f64).ceil() as usize).clamp(1, v.len());
    v[rank - 1]
}

fn stat(xs: &[f64]) -> Value { json!({"median": round3(median(xs)), "p95": round3(p95(xs))}) }

fn max(xs: &[f64]) -> f64 { xs.iter().copied().fold(f64::MIN, f64::max) }

// ---------------------------------------------------------------------------------------------
// Programs and patches

/// One instantiated state program: its bundle and the verified program it starts as.
struct Program {
    size: Size,
    bundle: PathBuf,
    initial: Prog,
}

fn program(env: &Env, size: Size) -> Result<Program, String> {
    let source = TEMPLATE.replace("{{N}}", &size.n.to_string());
    let (initial, checked) = pipeline::program(&source, &format!("state-{}.zorn", size.label))?;
    let bundle = pipeline::program_bundle(&checked, &env.new_dir("bundle-")?)?;
    Ok(Program { size, bundle, initial })
}

/// The program a host currently runs, as tracked by the client, with the generation counter.
struct Live {
    prog: Prog,
    /// `step` increments with `1 + s.tick` instead of `s.tick + 1`.
    alt_step: bool,
    /// `P` carries the extra field `e`.
    has_e: bool,
    generation: u64,
    n: u64,
}

impl Live {
    fn new(p: &Program, generation: u64) -> Live {
        Live { prog: p.initial.clone(), alt_step: false, has_e: false, generation, n: p.size.n }
    }

    /// The patch that moves to the other variant of `kind`, against the current program.
    fn patch_text(&self, kind: Kind) -> Result<String, String> {
        let base = self.prog.ir_hash();
        Ok(match kind {
            Kind::CodeOnly => {
                let tick = if self.alt_step { "s.tick + 1" } else { "1 + s.tick" };
                format!("patch bstate base #{base} {{
    fn bstate.step(inout s: S, dt: f64) caps [clock] -> void {{
        let now: u64 = zorn_clock_now_ns();
        if s.last_ns != 0 && now > s.last_ns {{
            let gap: u64 = now - s.last_ns;
            if gap > s.max_gap_ns {{
                s.max_gap_ns = gap;
            }}
        }}
        s.last_ns = now;
        s.tick = {tick};
    }}
}}
")
            }
            Kind::Migrating => {
                let p_hash = self.prog.type_hash("P")?;
                let to_e = !self.has_e;
                let (fields, conv, extra) = if to_e {
                    ("a: u64, b: u64, c: u64, d: u64, e: u64", "P { e: 0u64, ..old }", ", e: 0u64")
                } else {
                    ("a: u64, b: u64, c: u64, d: u64", "P { a: old.a, b: old.b, c: old.c, d: old.d }", "")
                };
                let n = self.n;
                format!("patch bstate base #{base} {{
    struct P {{ {fields} }}

    migrate P#{p_hash} -> P (old) {{
        return {conv};
    }}

    fn bstate.init() -> S {{
        let mut ps: Arena<P> = arena_new();
        for i in 0u64..{n}u64 {{
            arena_alloc(inout ps, P {{ a: i, b: i, c: i, d: i{extra} }});
        }}
        return S {{ tick: 0, last_ns: 0, max_gap_ns: 0, ps: move ps }};
    }}
}}
")
            }
        })
    }

    fn advance(&mut self, kind: Kind, merged: Prog) {
        self.prog = merged;
        self.generation += 1;
        match kind {
            Kind::CodeOnly => self.alt_step = !self.alt_step,
            Kind::Migrating => self.has_e = !self.has_e,
        }
    }
}

fn granted() -> Vec<String> { GRANTED.iter().map(|s| s.to_string()).collect() }

/// Builds a patch to the other variant of `kind` in a fresh scratch directory.
fn build(env: &Env, live: &Live, kind: Kind, triple: &str) -> Result<Built, String> {
    let text = live.patch_text(kind)?;
    let b = pipeline::build_patch(&live.prog, &granted(), &text, triple, &env.new_dir("patch-")?)?;
    if b.migrates != (kind == Kind::Migrating) {
        return Err(format!("the {} patch has migrates = {}", kind.name(), b.migrates));
    }
    Ok(b)
}

/// Submits a built patch over the socket and checks the committed result. Returns the client-side
/// round trip of the `patch` request in ms.
fn submit(host: &mut Host, live: &mut Live, b: &Built, kind: Kind, probation: u64, snapshot: &str) -> Result<f64, String> {
    if b.base_ir_hash != live.prog.ir_hash() { return Err("internal: patch built against another base".into()); }
    let params = json!({"so_path": b.so, "ir_hash": b.ir_hash, "base_ir_hash": b.base_ir_hash,
        "probation_ticks": probation, "deadline_ms": DEADLINE_MS, "snapshot": snapshot, "grant": [], "note": "zorn-bench-latency"});
    let t = Instant::now();
    let reply = host.request("patch", params, Some(REQUEST_TIMEOUT_MS))?;
    let ms = ms_since(t);
    if reply["ok"] != json!(true) { return Err(format!("{} patch refused: {}", kind.name(), reply["error"])); }
    let r = &reply["result"];
    let expect = json!({"old_gen": live.generation, "new_gen": live.generation + 1, "migrated": kind == Kind::Migrating, "probation_ticks": probation});
    for k in ["old_gen", "new_gen", "migrated", "probation_ticks"] {
        if r[k] != expect[k] { return Err(format!("{} patch: {k} is {}, expected {} (reply {r})", kind.name(), r[k], expect[k])); }
    }
    live.advance(kind, b.merged.clone());
    Ok(ms)
}

/// Checks that the arena still holds its `n` elements with their initial values (`a..d` equal
/// to the slot index; `e == 0` when the field exists), sampled at both ends.
fn check_values(host: &mut Host, live: &Live) -> Result<(), String> {
    let n = live.n;
    for offset in [0, n - 2] {
        let r = host.call("state", json!({"path": "ps", "offset": offset, "limit": 2}))?;
        let v = &r["value"];
        if v["len"] != json!(n) { return Err(format!("arena len is {}, expected {n}", v["len"])); }
        let items = v["items"].as_array().ok_or("state ps: no items")?;
        if items.len() != 2 { return Err(format!("state ps offset {offset}: {} items", items.len())); }
        for (k, item) in items.iter().enumerate() {
            let i = offset + k as u64;
            let val = &item["value"];
            let mut want = json!({"a": i, "b": i, "c": i, "d": i});
            if live.has_e { want["e"] = json!(0); }
            if item["handle"]["index"] != json!(i) || *val != want {
                return Err(format!("element {i} changed: {item}, expected {want}"));
            }
        }
    }
    Ok(())
}

fn check_live_hash(host: &mut Host, live: &Live) -> Result<(), String> {
    let r = host.call("inspect", json!({"brief": true}))?;
    if r["ir_hash"].as_str() != Some(live.prog.ir_hash()) || r["generation"] != json!(live.generation) {
        return Err(format!("the host runs {} generation {}, the client expects {} generation {}",
            r["ir_hash"], r["generation"], live.prog.ir_hash(), live.generation));
    }
    Ok(())
}

fn start_live(env: &Env, p: &Program, flags: &[&str]) -> Result<(Host, Live), String> {
    let flags: Vec<String> = flags.iter().map(|s| s.to_string()).collect();
    let (mut host, _) = env.start(&p.bundle, &flags)?;
    let live = Live::new(p, 1);
    check_live_hash(&mut host, &live)?;
    Ok((host, live))
}

// ---------------------------------------------------------------------------------------------
// Item 4: patch latency by phase

fn patch_latency(env: &Env, host: &mut Host, live: &mut Live, size: Size, kind: Kind, runs: usize, cli_runs: usize,
    triple: &str) -> Result<Value, String>
{
    let (mut verify, mut generate, mut compile, mut submit_ms, mut total) = (vec![], vec![], vec![], vec![], vec![]);
    for _ in 0..runs {
        let b = build(env, live, kind, triple)?;
        let t0 = host.tick()?;
        let ms = submit(host, live, &b, kind, 1, "full")?;
        let t1 = host.tick()?;
        if t1 != t0 + 1 { return Err(format!("tick {t0} -> {t1} across a patch with one probation tick on a paused host")); }
        check_values(host, live)?;
        let _ = std::fs::remove_dir_all(b.so.parent().unwrap_or(Path::new("/nonexistent")));
        verify.push(b.verify_ms);
        generate.push(b.generate_ms);
        compile.push(b.compile_ms);
        submit_ms.push(ms);
        total.push(b.verify_ms + b.generate_ms + b.compile_ms + ms);
    }
    let memory = match kind {
        Kind::CodeOnly => snapshot_sizes(host, live)?,
        Kind::Migrating => Value::Null,
    };
    // End-to-end `zorn patch` (fetch the live IR, verify, build, submit) for reference.
    let mut cli = vec![];
    let socket = host.socket.to_string_lossy().into_owned();
    for _ in 0..cli_runs {
        let text = live.patch_text(kind)?;
        let dir = env.new_dir("cli-")?;
        let file = dir.join("patch.zorn");
        std::fs::write(&file, &text).map_err(|e| e.to_string())?;
        let merged = pipeline::verify_only(&live.prog, &granted(), &text)?;
        let t0 = host.tick()?;
        let (v, ms) = env.cli(&["patch", &socket, &file.to_string_lossy()])?;
        let r = &v["result"];
        if r["new_gen"] != json!(live.generation + 1) || r["migrated"] != json!(kind == Kind::Migrating) || r["ir_hash"].as_str() != Some(merged.ir_hash()) {
            return Err(format!("zorn patch: unexpected result {r}"));
        }
        live.advance(kind, merged);
        if host.tick()? != t0 + 1 { return Err("zorn patch: the tick did not advance by the probation tick".into()); }
        check_values(host, live)?;
        let _ = std::fs::remove_dir_all(&dir);
        cli.push(ms);
    }
    check_live_hash(host, live)?;
    let sub = median(&submit_ms);
    let (budget, within) = match kind {
        Kind::CodeOnly if size.bytes <= BUDGET_MAX_STATE_BYTES => (json!(BUDGET_SUBMIT_MS), json!(sub <= BUDGET_SUBMIT_MS)),
        _ => (Value::Null, Value::Null),
    };
    eprintln!("  patch {} {}: verify {:.2} ms, generate {:.2} ms, compile {:.1} ms, submit-to-commit {:.2} ms (medians)",
        kind.name(), size.label, median(&verify), median(&generate), median(&compile), sub);
    Ok(json!({"kind": kind.name(), "state": size.label, "state_bytes_nominal": size.bytes, "elements": size.n, "runs": runs,
        "phases_ms": {"verify": stat(&verify), "generate": stat(&generate), "compile": stat(&compile),
            "submit_to_commit": stat(&submit_ms), "total": stat(&total)},
        "cli_patch_ms_median": if cli.is_empty() { Value::Null } else { json!(round3(median(&cli))) },
        "memory": memory, "budget_submit_to_commit_ms": budget, "within_budget": within}))
}

/// Bytes behind the newest code-only full snapshot: the occupied element payload, what the clone
/// copies (the root block plus the slots and generations below the arena's high-water mark,
/// `runtime/src/arena.c`), and what `inspect` charges the live and the snapshot domain (both
/// include the arena's spare capacity, which the clone reserves without touching).
fn snapshot_sizes(host: &mut Host, live: &Live) -> Result<Value, String> {
    let (root, _) = live.prog.layout("S")?;
    let (elem, align) = live.prog.layout("P")?;
    // Slot layout of `zorn_arena_init_in`: at least 4 bytes, aligned to at least 4.
    let align = align.max(4);
    let stride = elem.max(4).div_ceil(align) * align;
    let r = host.call("state", json!({"path": "ps", "limit": 1}))?;
    let (len, high) = (r["value"]["len"].as_u64(), r["value"]["slots"].as_u64());
    let (Some(len), Some(high)) = (len, high) else { return Err(format!("state ps: no len or slots: {r}")) };
    let copied = root + high * (stride + 4);
    let m = &host.call("inspect", json!({}))?["memory"];
    let live_bytes = m["live"]["bytes"].as_u64().ok_or_else(|| format!("inspect: no live bytes: {m}"))?;
    let snapshot = m["snapshots"].as_array().and_then(|s| s.iter().max_by_key(|x| x["gen"].as_u64()))
        .ok_or_else(|| format!("inspect: no retained snapshot after a full code-only patch: {m}"))?;
    let snapshot_bytes = snapshot["bytes"].as_u64().ok_or_else(|| format!("inspect: no snapshot bytes: {snapshot}"))?;
    // The snapshot charges the same root and capacity as the live state; the rest is spare slots.
    if snapshot_bytes != live_bytes || snapshot_bytes < copied || (snapshot_bytes - copied) % (stride + 4) != 0 {
        return Err(format!("snapshot charges {snapshot_bytes} B, live {live_bytes} B, copied {copied} B: inconsistent layout"));
    }
    Ok(json!({"element_bytes": len * elem, "copied_bytes": copied, "live_charged_bytes": live_bytes,
        "snapshot_charged_bytes": snapshot_bytes}))
}

// ---------------------------------------------------------------------------------------------
// Item 5: pause time across a patch on a ticking host

/// Prebuilt patches and gap-reset units, keyed by the program they apply to: a pause sample
/// measures the host, not the compiler, so builds are reused across repeats.
struct Cache<'a> {
    env: &'a Env,
    triple: &'a str,
    patches: HashMap<(String, Kind), Rc<Built>>,
    resets: HashMap<String, PathBuf>,
}

impl Cache<'_> {
    fn patch(&mut self, live: &Live, kind: Kind) -> Result<Rc<Built>, String> {
        let key = (live.prog.ir_hash().to_string(), kind);
        if let Some(b) = self.patches.get(&key) { return Ok(b.clone()); }
        let b = Rc::new(build(self.env, live, kind, self.triple)?);
        self.patches.insert(key, b.clone());
        Ok(b)
    }

    /// An `exec` unit that clears the gap record (`last_ns = 0` makes the next tick skip its gap).
    fn reset(&mut self, live: &Live) -> Result<PathBuf, String> {
        let key = live.prog.ir_hash().to_string();
        if let Some(p) = self.resets.get(&key) { return Ok(p.clone()); }
        let so = pipeline::build_repl_unit(&live.prog, "state.last_ns = 0u64; state.max_gap_ns = 0u64;", true,
            &self.env.new_dir("reset-")?)?;
        self.resets.insert(key, so.clone());
        Ok(so)
    }
}

fn wait_ticks(host: &mut Host, from: u64, count: u64) -> Result<u64, String> {
    let t = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(TICK_MS));
        let tick = host.tick()?;
        if tick >= from + count { return Ok(tick); }
        if t.elapsed() > Duration::from_secs(30) { return Err(format!("the host stopped ticking at {tick}")); }
    }
}

struct PauseCase {
    name: &'static str,
    kind: Kind,
    snapshot: &'static str,
    probation: u64,
}

const PAUSE_CASES: [PauseCase; 5] = [
    PauseCase { name: "code_only_full_p0", kind: Kind::CodeOnly, snapshot: "full", probation: 0 },
    PauseCase { name: "code_only_none_p0", kind: Kind::CodeOnly, snapshot: "none", probation: 0 },
    PauseCase { name: "code_only_full_p1", kind: Kind::CodeOnly, snapshot: "full", probation: 1 },
    PauseCase { name: "migrating_p0", kind: Kind::Migrating, snapshot: "full", probation: 0 },
    PauseCase { name: "migrating_p1", kind: Kind::Migrating, snapshot: "full", probation: 1 },
];

fn pause(cache: &mut Cache, host: &mut Host, live: &mut Live, size: Size, case: &PauseCase, repeats: usize) -> Result<Value, String> {
    let mut gaps = vec![];
    for _ in 0..repeats {
        let reset = cache.reset(live)?;
        let b = cache.patch(live, case.kind)?;
        host.call_t("exec", json!({"so_path": reset, "base_ir_hash": live.prog.ir_hash(), "deadline_ms": DEADLINE_MS}),
            Some(REQUEST_TIMEOUT_MS))?;
        let start = host.tick()?;
        let t0 = wait_ticks(host, start, WINDOW_TICKS + 1)?;
        submit(host, live, &b, case.kind, case.probation, case.snapshot)?;
        let after = host.tick()?;
        if after < t0 + case.probation { return Err(format!("tick went from {t0} to {after} across a patch")); }
        wait_ticks(host, after, WINDOW_TICKS)?;
        let gap_ns = host.call("state", json!({"path": "max_gap_ns"}))?["value"].as_u64().ok_or("max_gap_ns: not a number")?;
        if gap_ns == 0 { return Err("no tick gap was recorded".into()); }
        check_values(host, live)?;
        gaps.push(gap_ns as f64 / 1e6);
    }
    let worst = max(&gaps);
    let pause_ms = worst - TICK_MS as f64;
    let (budget, within) = if size.bytes <= BUDGET_MAX_STATE_BYTES { (json!(TICK_MS), json!(pause_ms <= TICK_MS as f64)) } else { (Value::Null, Value::Null) };
    eprintln!("  pause {} {}: max gap {:.2} ms (median of max {:.2} ms)", case.name, size.label, worst, median(&gaps));
    Ok(json!({"case": case.name, "state": size.label, "tick_ms": TICK_MS, "repeats": repeats, "max_gap_ms": round3(worst),
        "median_max_gap_ms": round3(median(&gaps)), "pause_ms": round3(pause_ms), "budget_ms": budget, "within_budget": within}))
}

// ---------------------------------------------------------------------------------------------
// Item 6 (part): eval round trip and checkpoint write/restore

fn eval(env: &Env, host: &mut Host, live: &Live, runs: usize) -> Result<Value, String> {
    let tick = host.tick()?;
    let so = pipeline::build_repl_unit(&live.prog, "state.tick", false, &env.new_dir("eval-")?)?;
    let mut host_ms = vec![];
    for _ in 0..runs {
        let t = Instant::now();
        let r = host.call_t("eval", json!({"so_path": so, "base_ir_hash": live.prog.ir_hash()}), Some(REQUEST_TIMEOUT_MS))?;
        host_ms.push(ms_since(t));
        if r["value"] != json!(tick) { return Err(format!("eval state.tick = {}, expected {tick}", r["value"])); }
    }
    let socket = host.socket.to_string_lossy().into_owned();
    let mut cli_ms = vec![];
    for _ in 0..runs {
        let (v, ms) = env.cli(&["eval", &socket, "state.tick"])?;
        if v["result"]["value"] != json!(tick) { return Err(format!("zorn eval state.tick = {}, expected {tick}", v["result"]["value"])); }
        cli_ms.push(ms);
    }
    eprintln!("  eval: CLI {:.1} ms, host {:.3} ms (medians)", median(&cli_ms), median(&host_ms));
    Ok(json!({"runs": runs, "cli_roundtrip_ms": stat(&cli_ms), "host_roundtrip_ms": stat(&host_ms)}))
}

fn checkpoint(env: &Env, p: &Program, runs: usize) -> Result<Value, String> {
    let size = p.size;
    let store = env.new_store(&format!("{}-", size.label))?;
    let store_flag = format!("--store={}", store.display());
    let (mut host, _) = env.start(&p.bundle, &["--paused".into(), store_flag.clone()])?;
    let r = host.call("tick", json!({"count": CKPT_TICK}))?;
    if r["tick"] != json!(CKPT_TICK) { return Err(format!("tick {CKPT_TICK}: {r}")); }
    let (mut write_ms, mut bytes) = (vec![], None);
    for _ in 0..runs {
        let t = Instant::now();
        let r = host.call_t("checkpoint", json!({}), Some(REQUEST_TIMEOUT_MS))?;
        write_ms.push(ms_since(t));
        if r["tick"] != json!(CKPT_TICK) { return Err(format!("checkpoint at tick {}, expected {CKPT_TICK}", r["tick"])); }
        let b = r["bytes"].as_u64().ok_or("checkpoint: no bytes")?;
        if b < size.n * 32 || bytes.is_some_and(|x| x != b) { return Err(format!("checkpoint of {b} bytes ({size:?})", size = size.label)); }
        bytes = Some(b);
    }
    host.stop()?;
    drop(host);
    let mut restore_ms = vec![];
    for _ in 0..runs {
        let (mut h, ms) = env.start(&p.bundle, &["--paused".into(), store_flag.clone(), "--restore".into()])?;
        let tick = h.tick()?;
        if tick != CKPT_TICK { return Err(format!("restored tick {tick}, checkpointed {CKPT_TICK}")); }
        let live = Live::new(p, 0);
        check_values(&mut h, &live)?;
        h.stop()?;
        restore_ms.push(ms);
    }
    let mut fresh_ms = vec![];
    for _ in 0..runs {
        let (mut h, ms) = env.start(&p.bundle, &["--paused".into()])?;
        if h.tick()? != 0 { return Err("a fresh start is not at tick 0".into()); }
        h.stop()?;
        fresh_ms.push(ms);
    }
    let _ = std::fs::remove_dir_all(&store);
    eprintln!("  checkpoint {}: {} bytes, write {:.2} ms, restore {:.1} ms, fresh start {:.1} ms (medians)",
        size.label, bytes.unwrap_or(0), median(&write_ms), median(&restore_ms), median(&fresh_ms));
    Ok(json!({"state": size.label, "state_bytes_nominal": size.bytes, "bytes": bytes, "runs": runs,
        "write_ms": stat(&write_ms), "restore_ms": stat(&restore_ms), "fresh_start_ms": stat(&fresh_ms)}))
}

// ---------------------------------------------------------------------------------------------

fn run_all(env: &Env, opts: &Opts) -> Result<Value, String> {
    let sizes: Vec<Size> = if opts.quick { SIZES[..2].to_vec() } else { SIZES.to_vec() };
    let runs = opts.runs;
    let cli_runs = if opts.quick { 1 } else { runs.min(5) };
    let pause_repeats = if opts.quick { 2 } else { 5 };
    eprintln!("zorn-bench-latency: {} runs, sizes {:?}; zorn {}; host {}", runs,
        sizes.iter().map(|s| s.label).collect::<Vec<_>>(), opts.zorn.display(), opts.host.display());
    let triple = pipeline::triple()?;
    let mut programs = vec![];
    for &size in &sizes {
        eprintln!("building the {} program", size.label);
        programs.push(program(env, size)?);
    }

    let mut latency = vec![];
    let mut eval_result = Value::Null;
    for p in &programs {
        eprintln!("patch latency, {} (paused host)", p.size.label);
        let (mut host, mut live) = start_live(env, p, &["--paused"])?;
        for kind in [Kind::CodeOnly, Kind::Migrating] {
            latency.push(patch_latency(env, &mut host, &mut live, p.size, kind, runs, cli_runs, &triple)?);
        }
        if p.size.label == "1KiB" {
            eprintln!("eval round trip (1KiB host)");
            eval_result = eval(env, &mut host, &live, runs)?;
        }
        host.stop()?;
    }

    let mut pauses = vec![];
    let mut cache = Cache { env, triple: &triple, patches: HashMap::new(), resets: HashMap::new() };
    for p in &programs {
        eprintln!("pause, {} (ticking host, --tick-ms {TICK_MS})", p.size.label);
        let tick_ms = TICK_MS.to_string();
        let (mut host, mut live) = start_live(env, p, &["--tick-ms", &tick_ms])?;
        for case in &PAUSE_CASES {
            pauses.push(pause(&mut cache, &mut host, &mut live, p.size, case, pause_repeats)?);
        }
        check_live_hash(&mut host, &live)?;
        host.stop()?;
    }

    let mut checkpoints = vec![];
    for p in &programs {
        eprintln!("checkpoint write and restore, {}", p.size.label);
        // A 100 MiB checkpoint is written, synced and restored per run: cap its runs.
        let n = if p.size.bytes > 1 << 20 { runs.min(10) } else { runs };
        checkpoints.push(checkpoint(env, p, n)?);
    }

    Ok(json!({"patch_latency": latency, "pause": pauses, "eval": eval_result, "checkpoint": checkpoints}))
}
