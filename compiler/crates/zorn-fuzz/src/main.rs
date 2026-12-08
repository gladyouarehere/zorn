//! `zorn-fuzz <syntax|check|ir|patch|all> [--seconds N] [--iterations N] [--seed S] [--corpus DIR]
//! [--artifacts DIR] [--strict] [--replay FILE...]`
//!
//! Prints exactly one JSON object on stdout. Exit status: 0 no new findings, 1 new findings (or,
//! with `--strict`, findings of known issues), 2 usage error, 3 the corpus or another input cannot
//! be read. Findings of the known, ticketed bugs of `zorn_fuzz::known` are listed under `known`.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use zorn_fuzz::{Config, Report, TargetKind, fuzz, replay};
use serde_json::{Value, json};

const USAGE: &str = "zorn-fuzz <syntax|check|ir|patch|all> [--seconds N] [--iterations N] [--seed S] [--corpus DIR] [--artifacts DIR] [--strict] [--replay FILE...]";

struct Args {
    targets: Vec<TargetKind>,
    config: Config,
    replay: Vec<PathBuf>,
    strict: bool,
}

fn parse(argv: &[String]) -> Result<Args, String> {
    let mut config = Config { inflight: true, ..Config::default() };
    let mut targets = None;
    let mut replay = Vec::new();
    let mut replaying = false;
    let mut strict = false;
    let mut i = 0;
    while i < argv.len() {
        let arg = argv[i].as_str();
        let mut value = |name: &str| -> Result<String, String> {
            i += 1;
            argv.get(i).cloned().ok_or_else(|| format!("{name} needs a value"))
        };
        match arg {
            "--seconds" => {
                let text = value(arg)?;
                let seconds: f64 = text.parse().ok().filter(|s: &f64| s.is_finite() && *s >= 0.0 && *s <= 1e7)
                    .ok_or_else(|| format!("--seconds {text:?} is not a non-negative number"))?;
                config.duration = Some(Duration::from_secs_f64(seconds));
                replaying = false;
            }
            "--iterations" => {
                let text = value(arg)?;
                config.iterations = Some(text.parse().map_err(|_| format!("--iterations {text:?} is not a count"))?);
                replaying = false;
            }
            "--seed" => {
                let text = value(arg)?;
                let parsed = match text.strip_prefix("0x") {
                    Some(hex) => u64::from_str_radix(hex, 16),
                    None => text.parse(),
                };
                config.seed = parsed.map_err(|_| format!("--seed {text:?} is not a 64-bit integer"))?;
                replaying = false;
            }
            "--corpus" => { config.conformance = PathBuf::from(value(arg)?); replaying = false; }
            "--artifacts" => { config.artifacts = Some(PathBuf::from(value(arg)?)); replaying = false; }
            "--replay" => { replaying = true; }
            "--strict" => { strict = true; replaying = false; }
            "-h" | "--help" => return Err("help".into()),
            _ if arg.starts_with("--") => return Err(format!("unknown option {arg}")),
            _ if replaying => replay.push(PathBuf::from(arg)),
            _ if targets.is_none() => {
                targets = Some(match arg {
                    "all" => TargetKind::ALL.to_vec(),
                    name => vec![TargetKind::from_name(name).ok_or_else(|| format!("unknown target {name:?}"))?],
                });
            }
            _ => return Err(format!("unexpected argument {arg:?}")),
        }
        i += 1;
    }
    let targets = targets.ok_or("missing target")?;
    if replaying && replay.is_empty() { return Err("--replay needs at least one file".into()); }
    if !replay.is_empty() && targets.len() != 1 { return Err("--replay needs a single target".into()); }
    if replay.is_empty() && config.iterations.is_none() && config.duration.is_none() {
        config.iterations = Some(1000);
    }
    Ok(Args { targets, config, replay, strict })
}

fn emit(value: &Value, code: u8) -> ExitCode {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    if writeln!(out, "{value}").and_then(|()| out.flush()).is_err() { return ExitCode::from(3); }
    ExitCode::from(code)
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let args = match parse(&argv) {
        Ok(args) => args,
        Err(message) => {
            return emit(&json!({"ok": false, "error": {"code": "E_USAGE", "message": message, "usage": USAGE}}), 2);
        }
    };
    let results: Vec<Result<Report, String>> = if !args.replay.is_empty() {
        vec![replay(args.targets[0], &args.replay, &args.config)]
    } else {
        // Each target gets the whole budget; they run side by side.
        let handles: Vec<_> = args.targets.iter().map(|&kind| {
            let config = args.config.clone();
            std::thread::spawn(move || fuzz(kind, &config))
        }).collect();
        handles.into_iter().map(|h| h.join().unwrap_or_else(|_| Err("fuzzing thread failed".into()))).collect()
    };
    let mut reports = Vec::new();
    for result in results {
        match result {
            Ok(report) => reports.push(report),
            Err(message) => {
                return emit(&json!({"ok": false, "error": {"code": "E_IO", "message": message}}), 3);
            }
        }
    }
    let ok = reports.iter().all(|r| r.passed(args.strict));
    emit(&json!({"ok": ok, "targets": reports.iter().map(Report::to_json).collect::<Vec<_>>()}), if ok { 0 } else { 1 })
}
