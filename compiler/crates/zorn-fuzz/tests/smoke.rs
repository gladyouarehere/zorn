//! Bounded, deterministic fuzzing: every target runs its whole seed corpus and a fixed number of
//! mutations from a fixed seed. Any new finding fails the test; findings of the ticketed bugs of
//! `zorn_fuzz::known::KNOWN_ISSUES` are allowed.

use std::path::Path;

use zorn_fuzz::known::KNOWN_ISSUES;
use zorn_fuzz::{Config, Report, TargetKind, corpus, fuzz, patch::PatchTarget, replay};

/// Mutations per target after the seed corpus. Chosen so the whole file stays well under 30 s in
/// a debug build; the `check` and `ir` targets verify every input twice and cost the most.
const ITERATIONS: [(TargetKind, u64); 4] =
    [(TargetKind::Syntax, 1500), (TargetKind::Check, 600), (TargetKind::Ir, 300), (TargetKind::Patch, 600)];

const SEED: u64 = 0x8d7f_9600_0000_0001;

fn config(name: &str) -> Config {
    Config {
        artifacts: Some(Path::new(env!("CARGO_TARGET_TMPDIR")).join("zorn-fuzz-smoke").join(name)),
        seed: SEED,
        ..Config::default()
    }
}

fn assert_clean(report: &Report) {
    let unexpected: Vec<_> = report.findings.iter().map(|f| f.to_json()).collect();
    assert!(unexpected.is_empty(), "{} new findings:\n{}", report.target.name(),
        serde_json::to_string_pretty(&unexpected).unwrap());
    assert!(report.known.iter().all(|f| f.ticket().is_some()));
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
        let report = replay(issue.targets[0], &[issue.reproducer_path()], &config("known")).unwrap();
        assert!(report.findings.is_empty(), "{}: {:?}", issue.reproducer, report.findings);
        assert!(report.known.iter().any(|f| f.key() == issue.key && f.ticket() == Some(issue.ticket)),
            "{} no longer reproduces {}; remove the entry if it is fixed", issue.reproducer, issue.key);
        assert!(report.passed(false) && !report.passed(true));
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
