//! `zorn run`: build a source program or start a bundle, binary or stored cell.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use zorn_cli::native_project::{ADAPTER_FILE, NativeProject};
use zorn_check::Platform;

use super::Command;
use crate::args::{Args, Spec};
use crate::launcher::{self, Launch};
use crate::output::{Ctx, EXIT_USAGE, Failure, Outcome, Success};
use crate::pipeline::{self, Scratch};
use crate::store;
use crate::target::runtime_dir;

/// The host flags of DESIGN.md §8.3 that take a value; passed through unchanged, except `--store`
/// (optional value), which is passed as one `--store=<absolute dir>` argument. `--expect-cell` is
/// not a `run` flag: `run <cell-name> --store` passes it to the host itself.
const HOST_VALUED: &[&str] = &["--tick-ms", "--dt", "--max-ticks", "--grant", "--step-deadline-ms", "--on-fault",
    "--check-invariants", "--snapshots", "--mem-limit", "--request-timeout-ms", "--store?", "--checkpoint-every"];

pub const COMMAND: Command = Command {
    name: "run",
    summary: "build if needed and start zorn-host (foreground, or --detach)",
    spec: Spec {
        usage: "zorn run <file.zorn | project.zornproj | package | bundle | cell.so | cell-name> [--detach] [--paused] [--tick-ms N] [--dt nominal|measured] \
[--max-ticks N] [--socket-dir DIR] [--grant a,b] [--step-deadline-ms N] [--on-fault park|exit|restore] \
[--check-invariants never|tick|N] [--snapshots N] [--mem-limit BYTES] [--request-timeout-ms N] \
[--store [DIR] | --store=DIR] [--restore] [--checkpoint-every N] [--allow-native] [-- ARG...]  (a cell-name needs --store: it runs the stored head; \
the program reads each ARG with arg(i))",
        valued: HOST_VALUED,
        flags: &["--detach", "--paused", "--restore", "--allow-native"],
        positional: (1, usize::MAX),
    },
    run,
};

/// The cell binary to start, the bundle facts, and the scratch directory that holds a fresh build.
/// This handles non-project inputs; a project is checked before looking up the host.
fn input(path: &str) -> Result<(PathBuf, Value, Option<Scratch>), Failure> {
    let p = Path::new(path);
    if p.is_dir() {
        let manifest_path = p.join("manifest.json");
        let bytes = std::fs::read(&manifest_path).map_err(|e| Failure::io(&manifest_path, "read the bundle manifest", &e))?;
        let manifest: Value = serde_json::from_slice(&bytes)
            .map_err(|e| Failure::new(EXIT_USAGE, "E_USAGE", format!("{} is not a bundle manifest: {e}", manifest_path.display()), json!({})))?;
        let Some(binary) = manifest["binary"].as_str() else {
            return Err(Failure::usage(format!("{} names no binary", manifest_path.display()), COMMAND.spec.usage));
        };
        let facts = json!({"cell_name": manifest["cell_name"], "ir_hash": manifest["ir_hash"],
            "state_type_hash": manifest["state_type_hash"], "bundle_hash": manifest["bundle_hash"], "dir": p,
            "uses_native": manifest["imports"].as_array().is_some_and(|imports| imports.iter().any(|i| i["cap"] == "native"))});
        return Ok((p.join(binary), facts, None));
    }
    if path.ends_with(".so") {
        if !p.is_file() { return Err(Failure::io(p, "read", &std::io::Error::from(std::io::ErrorKind::NotFound))); }
        return Ok((p.to_path_buf(), json!({}), None));
    }
    Err(Failure::usage("expected a stored cell, a bundle or a cell binary", COMMAND.spec.usage))
}

/// A source program with a main block runs once (DESIGN.md §10.6.1): it has nothing to detach,
/// pause or store, and it may run longer than the ready timeout before its ready line.
fn refuse_run_once_flags(args: &Args) -> Result<(), Failure> {
    for flag in ["--detach", "--paused", "--store", "--restore"] {
        if args.has(flag) || args.ordered.iter().any(|(name, _)| name == flag) {
            return Err(Failure::new(EXIT_USAGE, "E_USAGE", format!("{flag} does not apply to a run-once program (top-level statements)"),
                json!({"flag": flag, "run_once": true})));
        }
    }
    Ok(())
}

fn build_input(ir: &zorn_ir::ProgramIr, native: Option<&(NativeProject, Platform)>) -> Result<(PathBuf, Value, Option<Scratch>), Failure> {
    let scratch = Scratch::new("run")?;
    let report = match native {
        Some((native, platform)) => pipeline::build_native(ir, platform, native, &scratch.0)?,
        None => pipeline::build(ir, &scratch.0)?,
    };
    let mut facts = pipeline::bundle_facts(&report);
    if let Some(o) = facts.as_object_mut() { o.remove("dir"); o.remove("binary"); o.remove("manifest"); }
    Ok((report.binary.clone(), facts, Some(scratch)))
}

fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    let store_opts = store::options(args)?;
    let target = &args.pos[0];
    // `run <cell-name> --store [DIR]`: nothing to build; the host runs the stored head.
    let stored = match &store_opts {
        Some(opts) if store::is_cell_name_target(target) => Some(store::stored_cell_dir(target, opts, COMMAND.spec.usage)?),
        _ => None,
    };
    // Check a source program before looking up the host, so a run-once program is known early.
    let p = Path::new(target.as_str());
    let source = (stored.is_none() && (pipeline::is_project(target) || (!p.is_dir() && !target.ends_with(".so"))))
        .then(|| {
            let (ast, native) = pipeline::parse_build_input(ctx, target, None)?;
            if native.is_some() { pipeline::native_permission(args.has("--allow-native"))?; }
            let (ir, platform) = pipeline::check_build_input(ctx, ast, native.as_ref())?;
            Ok::<_, Failure>((ir, native.zip(platform)))
        }).transpose()?;
    // Validate the recorded program and generated C before using the package.
    let packaged = if let Some((package, project)) = crate::package::read(p)? {
        let ast = pipeline::parse_project(ctx, &project)?;
        let ir = pipeline::check(ctx, ast)?;
        package.verify_run_once(p, zorn_ir::is_run_once(&ir.ast))?;
        package.verify_hashes(p, &pipeline::finalize(&ir)?.ir_hash, &crate::package::generated_hash(p)?)?;
        Some((package, ir))
    } else {
        None
    };
    let run_once = packaged.as_ref().is_some_and(|(package, _)| package.run_once) || source.as_ref().is_some_and(|(ir, _)| zorn_ir::is_run_once(&ir.ast));
    if run_once { refuse_run_once_flags(args)?; }
    let host = launcher::find_host()?;
    let (mut so, mut facts, mut scratch) = match &stored {
        Some(_) => (None, json!({}), None),
        None => {
            let (so, facts, scratch) = match &source {
                Some((ir, native)) => build_input(ir, native.as_ref())?,
                None => input(target)?,
            };
            (Some(so), facts, scratch)
        }
    };
    if let Some((package, ir)) = &packaged {
        package.verify_hashes(p, facts["ir_hash"].as_str().unwrap_or(""), facts["bundle_hash"].as_str().unwrap_or(""))?;
        if let Some(expected) = &package.binary_hash {
            let stage = Scratch::new("package-run")?;
            let binary = stage.0.join("cell.so");
            package.stage_binary(p, so.as_deref().expect("a package has a binary"), &binary, expected)?;
            so = Some(binary);
            scratch = Some(stage);
        } else {
            let (binary, mut rebuilt_facts, rebuilt_scratch) = build_input(ir, None)?;
            rebuilt_facts["dir"] = json!(p);
            so = Some(binary);
            facts = rebuilt_facts;
            scratch = rebuilt_scratch;
        }
    }
    // The store directory, passed explicitly when known: DIR, else the default for the cell name.
    let store_dir: Option<PathBuf> = store_opts.as_ref().and_then(|opts| stored.clone().or_else(|| opts.dir.clone())
        .or_else(|| facts["cell_name"].as_str().and_then(store::default_dir)));
    let mut host_args = Vec::new();
    if source.as_ref().is_some_and(|(_, native)| native.is_some()) || facts["uses_native"] == true {
        pipeline::native_permission(args.has("--allow-native"))?;
        let dir = so.as_deref().and_then(Path::parent).expect("a native bundle has a binary");
        let adapter = std::fs::canonicalize(dir.join(ADAPTER_FILE)).map_err(|e| Failure::io(dir.join(ADAPTER_FILE), "resolve trusted native adapter", &e))?;
        let adapter = adapter.into_os_string().into_string().map_err(|_| Failure::usage("native adapter path must be UTF-8", COMMAND.spec.usage))?;
        host_args.extend(["--native-adapter".to_string(), adapter]);
    }
    if store_opts.is_some() { host_args.push(store::host_arg(store_dir.as_deref())); }
    // The host checks the name against the stored head under the store lock (DESIGN.md §7.8).
    if stored.is_some() { host_args.extend(["--expect-cell".to_string(), target.clone()]); }
    for (name, value) in &args.ordered {
        if matches!(name.as_str(), "--detach" | "--store" | "--allow-native") { continue; }
        host_args.push(name.clone());
        if let Some(v) = value { host_args.push(v.clone()); }
    }
    // The program's arguments, in order (§10.6.5). Those after `--` keep their exact bytes.
    let exact = args.pos.len().saturating_sub(ctx.operands.len());
    let program_args: Vec<std::ffi::OsString> = (1..args.pos.len())
        .map(|k| if k >= exact { ctx.operands[k - exact].clone() } else { args.pos[k].clone().into() }).collect();
    let dir = runtime_dir(ctx);
    let launch = Launch { host: host.clone(), so: so.as_deref(), host_args, runtime_dir: dir.clone(), detach: args.has("--detach"), json: ctx.json,
        ready_timeout: (!run_once).then_some(launcher::READY_TIMEOUT), program_args };
    let base = |ready: &launcher::Ready| {
        let mut v = facts.clone();
        if !v.is_object() { v = json!({}); }
        v["pid"] = json!(ready.pid);
        v["cell_name"] = json!(ready.cell_name);
        v["socket"] = json!(ready.socket);
        v["id"] = json!(format!("{}-{}", ready.cell_name, ready.pid));
        v["runtime_dir"] = json!(dir);
        v["host"] = json!(host);
        if ready.run_once { v["run_once"] = json!(true); }
        if store_opts.is_some() { v["store_dir"] = json!(store_dir); }
        if let Some(s) = &ready.store { v["store"] = s.clone(); }
        v
    };
    if launch.detach {
        let (ready, log) = launcher::detach(&launch)?;
        drop(scratch);
        let mut result = base(&ready);
        result["detached"] = json!(true);
        result["log"] = json!(log);
        let mut human = format!("started {}-{} (pid {})\n  socket {}\n  log    {}", ready.cell_name, ready.pid, ready.pid, ready.socket, log.display());
        let shown = store_dir.as_ref().map(|d| d.display().to_string())
            .or_else(|| ready.store.as_ref().and_then(|s| s["dir"].as_str()).map(String::from));
        if let Some(d) = shown { human.push_str(&format!("\n  store  {d}")); }
        return Ok(Success::with_human(result, human));
    }
    let json_mode = ctx.json;
    let mut scratch = scratch;
    let (ready, status) = launcher::foreground(&launch, |ready| {
        scratch.take();
        if !json_mode && !ready.run_once {
            eprintln!("zorn: {}-{} running (socket {}); Ctrl-C stops it", ready.cell_name, ready.pid, ready.socket);
        }
    })?;
    let mut result = base(&ready);
    result["detached"] = json!(false);
    result["exit_status"] = json!(status.code());
    // A run-once program's stdout is its own output only (§10.6.1), and its exit status is this
    // command's exit status in both modes (§10.6.5).
    if ready.run_once {
        let code = status.code().and_then(|c| u8::try_from(c).ok()).unwrap_or(0);
        return Ok(Success::with_human(result, String::new()).with_exit(code));
    }
    let human = format!("{}-{} exited with status {}", ready.cell_name, ready.pid, status.code().unwrap_or(0));
    Ok(Success::with_human(result, human))
}
