//! Bounded, deterministic fuzzing: every target runs its whole seed corpus and a fixed number of
//! mutations from a fixed seed. Any finding fails the test unless it matches `KNOWN_ISSUES`.

use std::path::{Path, PathBuf};

use al_fuzz::{Config, Finding, Report, TargetKind, corpus, fuzz, patch::PatchTarget, replay};

/// Findings caused by known compiler bugs, matched narrowly by target and finding key (the text
/// before ` | ` in the message). Each entry names its minimized reproducer under `corpus/known/`
/// and the ticket that tracks the bug; remove the entry together with the fix.
struct KnownIssue {
    /// Targets that observe the bug; the first one replays the reproducer.
    targets: &'static [&'static str],
    key: &'static str,
    reproducer: &'static str,
    ticket: &'static str,
}

const KNOWN_ISSUES: &[KnownIssue] = &[
    // `al-check/src/body.rs` derives sub-spans with `offset`, `head` and `arm_pattern`, which assume
    // that `Name::V` or `module::f` is written on one line without trivia. The parser accepts
    // whitespace, line breaks and comments around `::`; the reported line and column then disagree
    // with the byte offsets, the span can split a UTF-8 character, and with spaces the span covers
    // `:` or comment text instead of the name.
    KnownIssue { targets: SPAN_TARGETS, key: "span-coordinates E_UNKNOWN_VARIANT",
        reproducer: "variant-payload-expr-across-lines.al", ticket: "tk-TODO" },
    KnownIssue { targets: SPAN_TARGETS, key: "span-coordinates E_UNKNOWN_VARIANT",
        reproducer: "variant-pattern-across-lines.al", ticket: "tk-TODO" },
    KnownIssue { targets: SPAN_TARGETS, key: "span-not-char-boundary E_UNKNOWN_VARIANT",
        reproducer: "variant-pattern-comment-utf8.al", ticket: "tk-TODO" },
    KnownIssue { targets: SPAN_TARGETS, key: "span-coordinates E_VARIANT_PAYLOAD",
        reproducer: "variant-pattern-payload-across-lines.al", ticket: "tk-TODO" },
    KnownIssue { targets: SPAN_TARGETS, key: "span-coordinates E_TYPE_MISMATCH",
        reproducer: "pattern-type-mismatch-across-lines.al", ticket: "tk-TODO" },
    KnownIssue { targets: SPAN_TARGETS, key: "span-coordinates E_UNKNOWN_NAME",
        reproducer: "qualified-call-across-lines.al", ticket: "tk-TODO" },
];

/// The targets that check diagnostics of `al-check`.
const SPAN_TARGETS: &[&str] = &["check", "ir", "patch"];

/// Mutations per target after the seed corpus. Chosen so the whole file stays well under 30 s in
/// a debug build; the `check` and `ir` targets verify every input twice and cost the most.
const ITERATIONS: [(TargetKind, u64); 4] =
    [(TargetKind::Syntax, 1500), (TargetKind::Check, 600), (TargetKind::Ir, 300), (TargetKind::Patch, 600)];

const SEED: u64 = 0x8d7f_9600_0000_0001;

fn config(name: &str) -> Config {
    Config {
        artifacts: Some(Path::new(env!("CARGO_TARGET_TMPDIR")).join("al-fuzz-smoke").join(name)),
        seed: SEED,
        ..Config::default()
    }
}

fn known(finding: &Finding) -> Option<&'static KnownIssue> {
    KNOWN_ISSUES.iter().find(|k| k.targets.contains(&finding.target.name()) && k.key == finding.key())
}

fn assert_clean(report: &Report) {
    let unexpected: Vec<_> = report.findings.iter().filter(|f| known(f).is_none()).map(|f| f.to_json()).collect();
    assert!(unexpected.is_empty(), "{} findings:\n{}", report.target.name(),
        serde_json::to_string_pretty(&unexpected).unwrap());
}

fn run(kind: TargetKind) {
    let iterations = ITERATIONS.iter().find(|(k, _)| *k == kind).unwrap().1;
    let config = Config { iterations: Some(iterations), ..config(kind.name()) };
    let report = fuzz(kind, &config).unwrap();
    assert!(report.seeds > 0);
    assert_eq!(report.executions, report.seeds as u64 + iterations);
    let deep = report.outcomes.iter().filter(|(stage, _)| !matches!(**stage, "parse_error" | "program_file" | "patch_file"))
        .map(|(_, n)| n).sum::<u64>();
    assert!(deep > 0, "no {} input got past the parser: {:?}", kind.name(), report.outcomes);
    assert_clean(&report);
}

#[test]
fn syntax_target() { run(TargetKind::Syntax) }

#[test]
fn check_target() { run(TargetKind::Check) }

#[test]
fn ir_target() { run(TargetKind::Ir) }

#[test]
fn patch_target() { run(TargetKind::Patch) }

#[test]
fn same_seed_same_run() {
    let config = Config { iterations: Some(300), artifacts: None, ..config("determinism") };
    let a = fuzz(TargetKind::Syntax, &config).unwrap();
    let b = fuzz(TargetKind::Syntax, &config).unwrap();
    assert_eq!((a.executions, a.pool, &a.outcomes), (b.executions, b.pool, &b.outcomes));
}

#[test]
fn known_reproducers_replay_as_documented() {
    for issue in KNOWN_ISSUES {
        assert!(issue.ticket.starts_with("tk-"), "{}", issue.reproducer);
        let kind = TargetKind::from_name(issue.targets[0]).unwrap();
        let file: PathBuf = corpus::default_corpus().join("known").join(issue.reproducer);
        let report = replay(kind, &[file], &config("known")).unwrap();
        assert!(report.findings.iter().any(|f| f.key() == issue.key),
            "{} no longer reproduces {}; remove the entry if it is fixed", issue.reproducer, issue.key);
    }
}

#[test]
fn patch_inputs_select_a_live_program_and_fill_its_hashes() {
    let target = PatchTarget::load(&corpus::default_conformance().join("patch")).unwrap();
    let (base, patch) = target.select(b"added_field\npatch counter base #{{ir_hash}} {}");
    assert_eq!(base.name, "added_field");
    assert_eq!(patch, b"patch counter base #{{ir_hash}} {}");
    let filled = String::from_utf8(base.substitute(b"#{{ir_hash}} #{{type_hash:CounterState}} #{{type_hash:Nope}} {{type_hash:")).unwrap();
    let state = &base.ir.types["CounterState"].type_hash;
    assert_eq!(filled, format!("#{} #{state} #{{{{type_hash:Nope}}}} {{{{type_hash:", base.base.ir_hash));
    // Any other first line still selects a program deterministically.
    assert_eq!(target.select(b"whatever\nx").0.name, target.select(b"whatever\ny").0.name);
    assert!(target.run(b"code_only\n").is_ok());
}
