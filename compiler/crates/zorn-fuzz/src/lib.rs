//! Dependency-free fuzzing and property testing of the zorn front end.
//!
//! Four targets (`syntax`, `check`, `ir`, `patch`, see [`targets`] and [`patch`]) take raw bytes and
//! report violated properties; the runner seeds them from the conformance corpus, mutates inputs
//! with a deterministic engine ([`mutate`]), catches panics, and saves every offending input.

pub mod corpus;
pub mod known;
pub mod mutate;
pub mod patch;
pub mod props;
pub mod targets;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashSet};
use std::panic::{self, AssertUnwindSafe, PanicHookInfo};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use mutate::{Mutator, Rng, fnv1a};

/// Every execution runs on a thread with this stack: the 8 MiB main-thread stack the `zorn`
/// CLI runs its pipeline on (it sets no stack size of its own), so a stack overflow here is one there.
pub const STACK_SIZE: usize = 8 << 20;

/// At most this many mutants are kept in the pool besides the seeds.
const POOL_LIMIT: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TargetKind { Syntax, Check, Ir, Patch }

impl TargetKind {
    pub const ALL: [TargetKind; 4] = [TargetKind::Syntax, TargetKind::Check, TargetKind::Ir, TargetKind::Patch];

    pub fn name(self) -> &'static str {
        match self { Self::Syntax => "syntax", Self::Check => "check", Self::Ir => "ir", Self::Patch => "patch" }
    }

    pub fn from_name(name: &str) -> Option<Self> { Self::ALL.into_iter().find(|k| k.name() == name) }

    /// What a stage of this target's signature means (the furthest point an input reached).
    pub fn stage_name(self, stage: u8) -> &'static str {
        match (self, stage) {
            (_, 0) => "parse_error",
            (Self::Syntax, 1) => "parsed_and_formatted",
            (Self::Check | Self::Ir, 1) => "patch_file",
            (Self::Check | Self::Ir, 2) => "lower_error",
            (Self::Check | Self::Ir, 3) => "check_error",
            (Self::Check, 4) => "verified",
            (Self::Ir, 5) => "verified_and_round_tripped",
            (Self::Patch, 1) => "program_file",
            (Self::Patch, 2) => "patch_rejected",
            (Self::Patch, 3) => "patch_verified",
            _ => "other",
        }
    }

    /// Inputs that reach at least this stage are preferred as mutation parents.
    fn deep_stage(self) -> u8 {
        match self { Self::Syntax => 1, Self::Check | Self::Ir => 3, Self::Patch => 2 }
    }
}

type Run = Box<dyn Fn(&[u8]) -> Result<u64, String> + Send + Sync>;

/// A loaded target: its properties as a function of the input bytes.
pub struct Target {
    pub kind: TargetKind,
    run: Run,
}

impl Target {
    /// Loads a target; `patch` reads its live programs from `<conformance>/patch`.
    pub fn new(kind: TargetKind, conformance: &Path) -> Result<Self, String> {
        let run: Run = match kind {
            TargetKind::Syntax => Box::new(targets::syntax_signature),
            TargetKind::Check => Box::new(targets::check_signature),
            TargetKind::Ir => Box::new(targets::ir_signature),
            TargetKind::Patch => {
                let target = patch::PatchTarget::load(&conformance.join("patch"))?;
                Box::new(move |input| target.run_signature(input))
            }
        };
        Ok(Self { kind, run })
    }

    /// Runs the properties once on the calling thread. A panic is returned as an `Err` whose key
    /// is the panic location; it prints nothing.
    pub fn execute(&self, input: &[u8]) -> Result<u64, String> {
        let _quiet = QuietPanics::install();
        FUZZING.with(|f| f.set(true));
        let result = panic::catch_unwind(AssertUnwindSafe(|| (self.run)(input)));
        FUZZING.with(|f| f.set(false));
        result.unwrap_or_else(|payload| {
            let message = payload.downcast_ref::<&str>().map(|s| s.to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned()).unwrap_or_else(|| "non-string panic".into());
            let location = LAST_PANIC.with(|l| l.borrow_mut().take()).unwrap_or_else(|| "unknown location".into());
            Err(format!("panic at {location} | {message}"))
        })
    }
}

// ---- Panic hook: silent for fuzzed executions, the previous hook for every other thread. ----

type Hook = Box<dyn Fn(&PanicHookInfo<'_>) + Send + Sync + 'static>;

thread_local! {
    static FUZZING: Cell<bool> = const { Cell::new(false) };
    static LAST_PANIC: RefCell<Option<String>> = const { RefCell::new(None) };
}

static HOOK: Mutex<(usize, Option<Arc<Hook>>)> = Mutex::new((0, None));

/// While any guard is alive, panics inside fuzzed executions print nothing (the runner reports
/// them); the previous hook is restored when the last guard is dropped.
struct QuietPanics;

impl QuietPanics {
    fn install() -> Self {
        let mut state = HOOK.lock().unwrap_or_else(|e| e.into_inner());
        if state.0 == 0 {
            let previous: Arc<Hook> = Arc::new(panic::take_hook());
            let delegate = previous.clone();
            panic::set_hook(Box::new(move |info| {
                if FUZZING.with(Cell::get) {
                    let location = info.location().map(|l| format!("{}:{}", l.file(), l.line()));
                    LAST_PANIC.with(|l| *l.borrow_mut() = location);
                } else {
                    delegate(info);
                }
            }));
            state.1 = Some(previous);
        }
        state.0 += 1;
        QuietPanics
    }
}

impl Drop for QuietPanics {
    fn drop(&mut self) {
        let mut state = HOOK.lock().unwrap_or_else(|e| e.into_inner());
        state.0 -= 1;
        if state.0 == 0 && let Some(previous) = state.1.take() {
            // Dropping the quiet hook releases its reference, so the original hook comes back as is.
            drop(panic::take_hook());
            match Arc::try_unwrap(previous) {
                Ok(hook) => panic::set_hook(hook),
                Err(shared) => panic::set_hook(Box::new(move |info| shared(info))),
            }
        }
    }
}

// ---- Runner ----

/// How a run is bounded and where it reads and writes.
#[derive(Debug, Clone)]
pub struct Config {
    /// The conformance corpus root (`tests/conformance`).
    pub conformance: PathBuf,
    /// The checked-in adversarial corpus (`corpus/`, one directory per target).
    pub corpus: PathBuf,
    /// Where offending inputs are written; `None` writes nothing.
    pub artifacts: Option<PathBuf>,
    pub seed: u64,
    /// Number of mutated executions after the seeds.
    pub iterations: Option<u64>,
    /// Wall-clock budget for the mutation phase.
    pub duration: Option<Duration>,
    /// Write each input to `<artifacts>/inflight-<target>` before running it, so an input that
    /// aborts the process (stack overflow) can be found afterwards.
    pub inflight: bool,
    /// Distinct findings reported per target.
    pub max_findings: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            conformance: corpus::default_conformance(),
            corpus: corpus::default_corpus(),
            artifacts: Some(default_artifacts()),
            seed: 0,
            iterations: None,
            duration: None,
            inflight: false,
            max_findings: 50,
        }
    }
}

/// `compiler/target/zorn-fuzz/artifacts`.
pub fn default_artifacts() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/zorn-fuzz/artifacts")
}

#[derive(Debug, Clone)]
pub struct Finding {
    pub target: TargetKind,
    pub seed: u64,
    /// `None` for a corpus seed or a replayed file, else the 1-based mutation number.
    pub iteration: Option<u64>,
    /// The seed file or replayed file, or `mutation`.
    pub origin: String,
    /// `<key> | <details>`.
    pub message: String,
    pub input_len: usize,
    pub artifact: Option<PathBuf>,
}

impl Finding {
    pub fn key(&self) -> &str { self.message.split(" | ").next().unwrap_or(&self.message) }

    pub fn to_json(&self) -> Value {
        json!({
            "target": self.target.name(),
            "seed": self.seed,
            "iteration": self.iteration,
            "origin": self.origin,
            "message": self.message,
            "input_len": self.input_len,
            "artifact": self.artifact.as_ref().map(|p| p.display().to_string()),
            "ticket": self.ticket(),
        })
    }
}

#[derive(Debug, Clone)]
pub struct Report {
    pub target: TargetKind,
    pub executions: u64,
    pub seeds: usize,
    pub pool: usize,
    pub seconds: f64,
    /// Executions without a finding, by the furthest stage they reached.
    pub outcomes: BTreeMap<&'static str, u64>,
    /// New findings: property violations that match no entry of [`known::KNOWN_ISSUES`].
    pub findings: Vec<Finding>,
    /// Findings of known, ticketed bugs ([`known::KNOWN_ISSUES`]).
    pub known: Vec<Finding>,
}

impl Report {
    pub fn to_json(&self) -> Value {
        json!({
            "target": self.target.name(),
            "executions": self.executions,
            "seeds": self.seeds,
            "pool": self.pool,
            "seconds": (self.seconds * 1000.0).round() / 1000.0,
            "outcomes": self.outcomes,
            "findings": self.findings.iter().map(Finding::to_json).collect::<Vec<_>>(),
            "known": self.known.iter().map(Finding::to_json).collect::<Vec<_>>(),
        })
    }

    /// Whether the run passes: no new findings, and with `strict` no known ones either.
    pub fn passed(&self, strict: bool) -> bool { self.findings.is_empty() && (!strict || self.known.is_empty()) }
}

struct Recorder<'a> {
    config: &'a Config,
    target: TargetKind,
    keys: HashSet<String>,
    findings: Vec<Finding>,
    known: Vec<Finding>,
}

impl Recorder<'_> {
    fn record(&mut self, iteration: Option<u64>, origin: &str, input: &[u8], message: String, save: bool) {
        let mut finding = Finding { target: self.target, seed: self.config.seed, iteration, origin: origin.into(),
            message, input_len: input.len(), artifact: None };
        let list_len = if finding.ticket().is_some() { self.known.len() } else { self.findings.len() };
        // One report per distinct key; the first (usually smallest-numbered) input represents it.
        if list_len >= self.config.max_findings || !self.keys.insert(finding.key().to_string()) { return; }
        if save && let Some(dir) = &self.config.artifacts {
            let path = dir.join(format!("{}-{:016x}", self.target.name(), fnv1a(input)));
            if std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&path, input)).is_ok() {
                finding.artifact = Some(path);
            }
        }
        if finding.ticket().is_some() { self.known.push(finding) } else { self.findings.push(finding) }
    }
}

/// Runs `f` on a fresh thread with [`STACK_SIZE`].
pub fn on_fuzz_thread<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    std::thread::Builder::new().name("zorn-fuzz".into()).stack_size(STACK_SIZE).spawn(f)
        .map_err(|e| format!("cannot start a fuzzing thread: {e}"))?
        .join().map_err(|_| "the fuzzing thread panicked outside a target".to_string())
}

/// Runs every seed of `kind`, then mutates until the configured bound.
pub fn fuzz(kind: TargetKind, config: &Config) -> Result<Report, String> {
    let config = config.clone();
    on_fuzz_thread(move || fuzz_here(kind, &config))?
}

fn fuzz_here(kind: TargetKind, config: &Config) -> Result<Report, String> {
    let _quiet = QuietPanics::install();
    let target = Target::new(kind, &config.conformance)?;
    let seeds = corpus::seeds(kind, &config.conformance, &config.corpus)?;
    let started = Instant::now();
    let inflight = config.artifacts.as_ref().filter(|_| config.inflight).map(|dir| {
        let _ = std::fs::create_dir_all(dir);
        dir.join(format!("inflight-{}", kind.name()))
    });
    let execute = |input: &[u8]| {
        if let Some(path) = &inflight { let _ = std::fs::write(path, input); }
        target.execute(input)
    };
    let mut recorder = Recorder { config, target: kind, keys: HashSet::new(), findings: Vec::new(), known: Vec::new() };
    let mut pool: Vec<Vec<u8>> = Vec::with_capacity(seeds.len());
    // Indices into `pool` of inputs that reached the target's deep stage.
    let mut deep: Vec<usize> = Vec::new();
    let mut signatures = HashSet::new();
    let mut executions = 0u64;
    let mut outcomes = BTreeMap::new();
    let mut count = |signature: u64| *outcomes.entry(kind.stage_name(props::stage_of(signature))).or_insert(0u64) += 1;
    let is_deep = |signature: u64| props::stage_of(signature) >= kind.deep_stage();
    for seed in &seeds {
        executions += 1;
        match execute(&seed.data) {
            Ok(signature) => {
                count(signature);
                signatures.insert(signature);
                if is_deep(signature) { deep.push(pool.len()); }
            }
            Err(message) => recorder.record(None, &seed.origin, &seed.data, message, true),
        }
        pool.push(seed.data.clone());
    }
    let seed_count = pool.len();
    let mutator = Mutator::default();
    let mut rng = Rng::new(config.seed);
    let mutation_start = Instant::now();
    let mut iteration = 0u64;
    loop {
        if config.iterations.is_some_and(|n| iteration >= n) { break; }
        if config.duration.is_some_and(|d| mutation_start.elapsed() >= d) { break; }
        if config.iterations.is_none() && config.duration.is_none() { break; }
        iteration += 1;
        // Most inputs stop at the parser; prefer parents that got further.
        let parent = if !deep.is_empty() && !rng.chance(4) { deep[rng.below(deep.len())] } else { rng.below(pool.len()) };
        let child = mutator.mutate(&mut rng, &pool[parent], &pool);
        executions += 1;
        match execute(&child) {
            Ok(signature) => {
                count(signature);
                if signatures.insert(signature) {
                    let slot = if pool.len() < seed_count + POOL_LIMIT {
                        pool.push(child);
                        pool.len() - 1
                    } else {
                        let slot = seed_count + rng.below(POOL_LIMIT);
                        pool[slot] = child;
                        deep.retain(|&i| i != slot);
                        slot
                    };
                    if is_deep(signature) { deep.push(slot); }
                }
            }
            Err(message) => recorder.record(Some(iteration), "mutation", &child, message, true),
        }
    }
    if let Some(path) = &inflight { let _ = std::fs::remove_file(path); }
    Ok(Report { target: kind, executions, seeds: seed_count, pool: pool.len(), seconds: started.elapsed().as_secs_f64(),
        outcomes, findings: recorder.findings, known: recorder.known })
}

/// Runs each file once (deterministic reproduction). Files are not copied to the artifacts.
pub fn replay(kind: TargetKind, files: &[PathBuf], config: &Config) -> Result<Report, String> {
    let config = config.clone();
    let files = files.to_vec();
    on_fuzz_thread(move || {
        let _quiet = QuietPanics::install();
        let target = Target::new(kind, &config.conformance)?;
        let started = Instant::now();
        let config = Config { max_findings: usize::MAX, ..config };
        let mut recorder = Recorder { config: &config, target: kind, keys: HashSet::new(), findings: Vec::new(), known: Vec::new() };
        let mut outcomes = BTreeMap::new();
        for file in &files {
            let input = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
            match target.execute(&input) {
                Ok(signature) => *outcomes.entry(kind.stage_name(props::stage_of(signature))).or_insert(0) += 1,
                Err(message) => {
                    // Every replayed file is reported, even when it repeats a key.
                    recorder.keys.clear();
                    recorder.record(None, &file.display().to_string(), &input, message, false);
                }
            }
        }
        Ok(Report { target: kind, executions: files.len() as u64, seeds: 0, pool: 0,
            seconds: started.elapsed().as_secs_f64(), outcomes, findings: recorder.findings, known: recorder.known })
    })?
}

#[cfg(test)]
mod tests {
    use super::*;
    use zorn_syntax::{Diagnostic, Span, diag::Severity};
    use props::{Source, check_diagnostics, front_end_registry};

    #[test]
    fn a_panicking_target_is_a_finding_with_its_location() {
        let target = Target { kind: TargetKind::Syntax, run: Box::new(|input| if input.is_empty() { panic!("boom") } else { Ok(0) }) };
        let message = target.execute(b"").unwrap_err();
        assert!(message.starts_with("panic at "), "{message}");
        assert!(message.contains("lib.rs") && message.ends_with("| boom"), "{message}");
        assert_eq!(target.execute(b"x"), Ok(0));
        assert_eq!(HOOK.lock().unwrap().0, 0, "the panic hook is restored");
    }

    #[test]
    fn diagnostics_with_bad_codes_or_spans_are_findings() {
        let text = "é\nab";
        let span = |start, end, line, col, end_line, end_col| Span {
            file: "fuzz.zorn".into(), start, end, line, col, end_line, end_col,
        };
        let diag = |code, span| Diagnostic { code, severity: Severity::Error, message: "m".into(), span,
            details: serde_json::json!({}), fixes: Vec::new() };
        let sources = [Source { label: "fuzz.zorn", bytes: text.as_bytes() }];
        let check = |d: Diagnostic| check_diagnostics(&[d], &sources, &front_end_registry());
        assert_eq!(check(diag("E_LEX_UNEXPECTED_CHAR", span(3, 5, 2, 1, 2, 3))), Ok(()));
        assert_eq!(check(diag("E_LEX_UNEXPECTED_CHAR", span(0, 2, 1, 1, 1, 2))), Ok(()));
        for (d, key) in [
            (diag("E_NOT_A_CODE", span(0, 0, 1, 1, 1, 1)), "unregistered-code"),
            (diag("E_LEX_UNEXPECTED_CHAR", span(0, 6, 1, 1, 2, 3)), "span-out-of-bounds"),
            (diag("E_LEX_UNEXPECTED_CHAR", span(2, 1, 1, 1, 1, 1)), "span-out-of-bounds"),
            (diag("E_LEX_UNEXPECTED_CHAR", span(1, 2, 1, 1, 1, 2)), "span-not-char-boundary"),
            (diag("E_LEX_UNEXPECTED_CHAR", span(3, 5, 2, 2, 2, 3)), "span-coordinates"),
            (diag("E_LEX_UNEXPECTED_CHAR", Span { file: "other.zorn".into(), ..span(0, 0, 1, 1, 1, 1) }), "span-unknown-file"),
        ] {
            let message = check(d).unwrap_err();
            assert!(message.starts_with(key), "{message}");
        }
    }
}
