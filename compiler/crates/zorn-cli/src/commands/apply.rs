//! Derive a patch from a checked, edited copy of the running program.
mod migrations;

use std::{fs::Metadata, path::{Path, PathBuf}};

use zorn_check::diff::{DerivedPatch, check_exact, derive_patch};
use zorn_check::Platform;
use zorn_ir::{PrefixError, ProgramIr, resolve_prefix};
use zorn_syntax::{FileKind, Program};
use serde_json::{Value, json};

use super::{Command, connect, patch, verify};
use crate::args::{Args, Spec};
use crate::client::Client;
use zorn_cli::native_project::NativeProject;
use crate::output::{Ctx, EXIT_DIAGNOSTICS, EXIT_USAGE, Failure, Outcome, Success};
use crate::pipeline::{self, Live, Scratch, Verified};

pub const COMMAND: Command = Command {
    name: "apply",
    summary: "derive and verify a patch from an edited full source",
    spec: Spec {
        usage: "zorn apply <target> <program.zorn | project.zornproj> (--base HASH | --assume-current) [--migrate FILE] [--dry-run] [--emit-patch FILE] [--probation-ticks N] [--deadline-ms N] [--snapshot full|none] [--grant caps] [--note TEXT] [--allow-native] [--base-generation N]",
        valued: &["--base", "--migrate", "--emit-patch", "--probation-ticks", "--deadline-ms", "--snapshot", "--grant", "--note", "--base-generation"],
        flags: &["--assume-current", "--dry-run", "--allow-native"], positional: (2, 2),
    },
    run,
};

fn check_base(args: &Args, live: &str) -> Result<(), Failure> {
    match (args.get("--base"), args.has("--assume-current")) {
        (None, false) => Err(Failure::new(EXIT_USAGE, "E_APPLY_BASE_REQUIRED",
            format!("pass the --base hash from the source you edited (live: #{live})"), json!({"ir_hash": live}))),
        (None, true) => Ok(()),
        (Some(_), true) => Err(Failure::usage("--base and --assume-current exclude each other", args.usage)),
        (Some(hash), false) => match resolve_prefix(hash, [live]) {
            Ok(_) => Ok(()),
            Err(PrefixError::Invalid) => Err(Failure::usage("--base needs 8 to 64 lowercase hex digits, optionally prefixed by #", args.usage)),
            Err(_) => Err(Failure::new(EXIT_DIAGNOSTICS, "E_PATCH_STALE_BASE", "the running program no longer matches the edited base",
                json!({"expected": live, "actual": hash.trim_start_matches('#')}))),
        },
    }
}

/// Checks an explicit `--base-generation` against the fetched generation. The returned value is
/// the one a submission pins: the requested generation, or the current one when none was given.
fn check_generation(args: &Args, live: &Live) -> Result<Option<u64>, Failure> {
    let requested = args.u64("--base-generation")?;
    let actual = live.generation.as_u64();
    if let Some(n) = requested && Some(n) != actual {
        return Err(Failure::new(EXIT_DIAGNOSTICS, "E_PATCH_STALE_BASE",
            "the running generation differs from --base-generation",
            json!({"active_generation": actual, "request_generation": n})));
    }
    Ok(requested.or(actual))
}

/// A native project may only replace its adapter on a target that already loaded one; a patch
/// never installs an adapter into a host that was started without native trust.
fn require_native_target(live: &Live) -> Result<(), Failure> {
    if live.native_platform.is_some() { return Ok(()); }
    Err(Failure::new(EXIT_USAGE, "E_USAGE",
        "this target was not started with a native adapter; a live patch cannot install one",
        json!({"reason": "native_target_required"})))
}

/// Old hosts have no adapter replacement path. Refuse before building any native code.
fn require_native_patch(client: &mut Client) -> Result<(), Failure> {
    let inspect = client.call("inspect", json!({"brief": true}))?;
    if inspect["native_adapter_patch"] == json!(true) { return Ok(()); }
    Err(Failure::new(EXIT_USAGE, "E_USAGE",
        "this host cannot replace a native adapter through a live patch; restart it on a host whose inspect reports native_adapter_patch",
        json!({"reason": "native_adapter_patch_unsupported", "native_adapter_patch": false})))
}

/// A patch derived from an edited full program and verified as the exact bytes a client replays.
pub(super) struct Derivation {
    pub changed: Vec<String>,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub verified: Verified,
    /// The merge keeps an order that differs from the edited source.
    pub reordered: bool,
}

/// Derives a patch against `base`, renders and reparses it, verifies those bytes with
/// `extra_grants` beyond the base's own grants and checks that the merge reproduces `edited`.
/// Shared by the live `apply` and the offline `diff`; neither writes nor submits anything here.
pub(super) fn derive(ctx: &mut Ctx, base: &Live, edited: &ProgramIr, migrate: Option<&str>, label: &str,
    extra_grants: &[String], inputs: Option<&mut Vec<(PathBuf, Metadata)>>, platform: Option<&Platform>,
) -> Result<Derivation, Failure> {
    let blocks = match migrate {
        Some(path) => migrations::load(path, &base.cell_name, &base.ir_hash, inputs)?,
        None => Vec::new(),
    };
    derive_with_migrations(ctx, base, edited, &blocks, label, extra_grants, platform)
}

pub(super) fn migration_from_bytes(source: &[u8], path: &str, base: &Live) -> Result<Vec<zorn_syntax::PatchItem>, Failure> {
    migrations::parse(source, path, &base.cell_name, &base.ir_hash)
}

pub(super) fn derive_with_migrations(ctx: &mut Ctx, base: &Live, edited: &ProgramIr, blocks: &[zorn_syntax::PatchItem],
    label: &str, extra_grants: &[String], platform: Option<&Platform>,
) -> Result<Derivation, Failure> {
    let DerivedPatch { patch, changed, added, removed } = derive_patch(&base.ir, edited, blocks).map_err(|ds| {
        ctx.extend(ds);
        Failure::diagnostics(&ctx.diagnostics)
    })?;
    let file = Program { span: patch.span.clone(), kind: FileKind::Patch(patch),
        focus: None, parts: None, cap_locations: None, trivia: Default::default() };
    let text = zorn_syntax::fmt_program(&file);
    // Verify the exact bytes that can be replayed, including migrate-body source spans.
    let (Some(Program { kind: FileKind::Patch(patch), .. }), _) = zorn_syntax::parse_program(&text, label) else {
        return Err(Failure::internal("the derived patch could not be parsed"));
    };
    let mut outcome = match platform {
        Some(platform) => base.verify_with(&patch, extra_grants, platform),
        None => base.verify(&patch, extra_grants),
    };
    if !outcome.diagnostics.is_empty() {
        ctx.add_source(label, &text);
        migrations::add_fixes(&mut outcome.diagnostics, &base.ir, edited, &patch.kind);
    }
    let verified = pipeline::checked_patch(ctx, text, outcome)?;
    let reordered = check_exact(verified.outcome.merged.as_ref().expect("verified"), edited).map_err(Failure::internal)?;
    Ok(Derivation { changed, added, removed, verified, reordered })
}

/// The derivation facts `apply` and `diff` both report.
pub(super) fn report(result: &mut Value, d: &Derivation) {
    result["changed"] = json!(d.changed);
    result["added"] = json!(d.added);
    result["removed"] = json!(d.removed);
    result["migration"] = json!(d.verified.outcome.plan);
    result["reordered"] = json!(d.reordered);
}

fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    let grants = args.list("--grant");
    let mut params = patch::params(args, &grants)?;
    let (_, mut client) = connect(ctx, args)?;
    let live = zorn_cli::parameterized_call::fetch_live(&mut client)?;
    check_base(args, &live.ir_hash)?;
    let generation = check_generation(args, &live)?;
    let emit = args.get("--emit-patch");
    let mut inputs = Vec::new();
    let (ast, native) = pipeline::parse_build_input(ctx, &args.pos[1], emit.is_some().then_some(&mut inputs))?;
    // `--allow-native` on a project that selects native inputs builds the adapter and the patch
    // together. A project without them stays an ordinary code edit.
    if native.is_some() && args.has("--allow-native") {
        require_native_target(&live)?;
        require_native_patch(&mut client)?;
        let generation = generation.ok_or_else(|| Failure::internal("the inspect reply has no generation"))?;
        let native = native.expect("native project");
        let (edited, platform) = pipeline::check_build_input(ctx, ast, Some(&native))?;
        let platform = platform.expect("native candidate platform");
        return native_apply(ctx, args, &mut client, &live, &edited, &native, &platform, generation,
            params, emit, inputs);
    }
    let edited = live.check_ast(ctx, ast, native.as_ref())?;
    if args.get("--base-generation").is_some() {
        params["base_generation"] = json!(generation);
    }
    let label = emit.unwrap_or("<derived-patch>");
    let derivation = derive(ctx, &live, &edited, args.get("--migrate"), label, &grants,
        emit.is_some().then_some(&mut inputs), None)?;
    let verified = &derivation.verified;
    if let Some(path) = emit {
        zorn_codegen_c::ensure_distinct_output(Path::new(path), &inputs).map_err(pipeline::codegen_failure)?;
        zorn_codegen_c::write_atomic(Path::new(path), verified.source.as_bytes()).map_err(|e| Failure::io(path, "write", &e))?;
    }
    let mut success = if args.has("--dry-run") {
        let facts = pipeline::verified_facts(verified, &live);
        let human = verify::human(&facts);
        Success::with_human(facts, human)
    } else {
        patch::submit(&mut client, &live, verified, params)?
    };
    report(&mut success.result, &derivation);
    if derivation.reordered && let Some(human) = &mut success.human {
        human.push_str(" (source order follows the patch merge)");
    }
    Ok(success)
}

/// The `--allow-native` path: the candidate program is verified against its own import registry,
/// and the cell patch plus its replacement adapter are staged together before one submission.
fn native_apply(ctx: &mut Ctx, args: &Args, client: &mut Client, live: &Live, edited: &ProgramIr,
    native: &NativeProject, platform: &Platform, generation: u64, params: Value, emit: Option<&str>,
    mut inputs: Vec<(PathBuf, Metadata)>,
) -> Outcome {
    let grants = args.list("--grant");
    if args.get("--migrate").is_none() && pipeline::finalize(edited)?.ir_hash == live.ir_hash {
        return adapter_only(args, client, live, edited, native, platform, generation, params, emit);
    }
    let label = emit.unwrap_or("<derived-patch>");
    let derivation = derive(ctx, live, edited, args.get("--migrate"), label, &grants,
        emit.is_some().then_some(&mut inputs), Some(platform))?;
    let verified = &derivation.verified;
    if let Some(path) = emit {
        zorn_codegen_c::ensure_distinct_output(Path::new(path), &inputs).map_err(pipeline::codegen_failure)?;
        zorn_codegen_c::write_atomic(Path::new(path), verified.source.as_bytes()).map_err(|e| Failure::io(path, "write", &e))?;
    }
    let mut success = if args.has("--dry-run") {
        let facts = pipeline::verified_facts(verified, live);
        let human = verify::human(&facts);
        Success::with_human(facts, human)
    } else {
        let scratch = Scratch::new("patch")?;
        let (built, adapter) = pipeline::build_native_patch(live, verified, native, platform, &scratch.0)?;
        let mut params = params;
        params["native_adapter_path"] = json!(adapter);
        params["base_generation"] = json!(generation);
        patch::deliver(client, live, built, pipeline::verified_facts(verified, live), params, scratch)?
    };
    report(&mut success.result, &derivation);
    success.result["native_adapter"] = json!(true);
    if let Some(human) = &mut success.human {
        human.push_str(if args.has("--dry-run") { " (native adapter not installed)" } else { " (native adapter replaced)" });
    }
    Ok(success)
}

/// A project whose program did not change still installs an edited adapter. The host accepts the
/// unchanged program as a patch of itself, so the ordinary code-only noop refusal does not apply.
fn adapter_only(args: &Args, client: &mut Client, live: &Live, edited: &ProgramIr, native: &NativeProject,
    platform: &Platform, generation: u64, params: Value, emit: Option<&str>,
) -> Outcome {
    if emit.is_some() {
        return Err(Failure::usage("an adapter-only change derives no patch text; drop --emit-patch", args.usage)
            .with_detail("native_adapter_only", json!(true)));
    }
    let fin = pipeline::finalize(edited)?;
    let facts = json!({
        "cell_name": fin.manifest.cell_name,
        "base_ir_hash": live.ir_hash,
        "ir_hash": fin.ir_hash,
        "state_type": fin.manifest.state_type,
        "state_type_hash": fin.manifest.state_type_hash,
        "migrates": false,
        "caps": fin.manifest.caps,
    });
    if args.has("--dry-run") {
        let human = verify::human(&facts);
        let mut success = Success::with_human(facts, human);
        adapter_only_facts(&mut success.result);
        return Ok(success);
    }
    let scratch = Scratch::new("patch")?;
    let (built, adapter) = pipeline::build_native_unchanged(edited, native, platform, &scratch.0, &live.ir_hash)?;
    let mut params = params;
    params["native_adapter_path"] = json!(adapter);
    params["base_generation"] = json!(generation);
    let mut success = patch::deliver(client, live, built, facts, params, scratch)?;
    adapter_only_facts(&mut success.result);
    if let Some(human) = &mut success.human { human.push_str(" (native adapter only)"); }
    Ok(success)
}

fn adapter_only_facts(result: &mut Value) {
    result["changed"] = json!([]);
    result["added"] = json!([]);
    result["removed"] = json!([]);
    result["migration"] = Value::Null;
    result["reordered"] = json!(false);
    result["native_adapter"] = json!(true);
    result["native_adapter_only"] = json!(true);
}
