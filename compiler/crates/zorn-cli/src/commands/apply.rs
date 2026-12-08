//! Derive a patch from a checked, edited copy of the running program.
mod migrations;

use std::{fs::Metadata, path::{Path, PathBuf}};

use zorn_check::diff::{DerivedPatch, check_exact, derive_patch};
use zorn_ir::{PrefixError, ProgramIr, resolve_prefix};
use zorn_syntax::{FileKind, Program};
use serde_json::{Value, json};

use super::{Command, connect, patch, verify};
use crate::args::{Args, Spec};
use crate::output::{Ctx, EXIT_DIAGNOSTICS, EXIT_USAGE, Failure, Outcome, Success};
use crate::pipeline::{self, Live, Verified};

pub const COMMAND: Command = Command {
    name: "apply",
    summary: "derive and verify a patch from an edited full source",
    spec: Spec {
        usage: "zorn apply <target> <program.zorn | project.zornproj> (--base HASH | --assume-current) [--migrate FILE] [--dry-run] [--emit-patch FILE] [--probation-ticks N] [--deadline-ms N] [--snapshot full|none] [--grant caps] [--note TEXT]",
        valued: &["--base", "--migrate", "--emit-patch", "--probation-ticks", "--deadline-ms", "--snapshot", "--grant", "--note"],
        flags: &["--assume-current", "--dry-run"], positional: (2, 2),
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
    extra_grants: &[String], inputs: Option<&mut Vec<(PathBuf, Metadata)>>,
) -> Result<Derivation, Failure> {
    let blocks = match migrate {
        Some(path) => migrations::load(path, &base.cell_name, &base.ir_hash, inputs)?,
        None => Vec::new(),
    };
    derive_with_migrations(ctx, base, edited, &blocks, label, extra_grants)
}

pub(super) fn migration_from_bytes(source: &[u8], path: &str, base: &Live) -> Result<Vec<zorn_syntax::PatchItem>, Failure> {
    migrations::parse(source, path, &base.cell_name, &base.ir_hash)
}

pub(super) fn derive_with_migrations(ctx: &mut Ctx, base: &Live, edited: &ProgramIr, blocks: &[zorn_syntax::PatchItem],
    label: &str, extra_grants: &[String],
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
    let mut outcome = base.verify(&patch, extra_grants);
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
    let params = patch::params(args, &grants)?;
    let (_, mut client) = connect(ctx, args)?;
    let live = zorn_cli::parameterized_call::fetch_live(&mut client)?;
    check_base(args, &live.ir_hash)?;
    let emit = args.get("--emit-patch");
    let mut inputs = Vec::new();
    let edited = if emit.is_some() {
        pipeline::check_file_recorded(ctx, &args.pos[1], &mut inputs)?
    } else {
        pipeline::check_file(ctx, &args.pos[1])?
    };
    let label = emit.unwrap_or("<derived-patch>");
    let derivation = derive(ctx, &live, &edited, args.get("--migrate"), label, &grants, emit.is_some().then_some(&mut inputs))?;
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
