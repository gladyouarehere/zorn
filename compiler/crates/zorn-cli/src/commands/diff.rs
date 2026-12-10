//! `zorn diff <base> <edited> [--migrate FILE]`: derive the ordinary patch that turns one
//! checked full program into another, offline (DESIGN.md §10.1).
//!
//! Both operands are complete programs (`.zorn` or `.zornproj`). The base plays the running program
//! of `apply`: the patch is anchored to its full IR hash, rendered, reparsed and verified exactly
//! as `apply` verifies it. Capabilities the edited program declares form a hypothetical ceiling
//! for that local verification only; nothing here is a grant. No target, host, store, socket,
//! C compiler or file write is involved.

use zorn_ir::{FinalIr, ProgramIr};
use zorn_syntax::{CellMemberKind, FileKind, ItemKind};
use serde_json::{Value, json};

use super::{Command, apply};
use crate::args::{Args, Spec};
use crate::output::{Ctx, Failure, Outcome, Success};
use crate::pipeline::{self, Live};

pub const COMMAND: Command = Command {
    name: "diff",
    summary: "derive a patch offline from two checked full programs",
    spec: Spec {
        usage: "zorn diff <base.zorn | base.zornproj> <edited.zorn | edited.zornproj> [--migrate FILE]",
        valued: &["--migrate"], flags: &[], positional: (2, 2),
    },
    run,
};

/// Treats a checked program as the base of a derivation. Like a fetched live program, it is the
/// decoding of its canonical `ir.json`, so `diff` and `apply` derive from identical input. It
/// carries no granted capabilities.
fn base(ctx: &mut Ctx, path: &str) -> Result<Live, Failure> {
    checked_base(pipeline::finalize(&pipeline::check_file(ctx, path)?)?)
}

/// The base of [`base`] from a program that has already been checked and finalized once.
pub(super) fn checked_base(checked: FinalIr) -> Result<Live, Failure> {
    let ir = zorn_ir::parse(&checked.ir_json)
        .map_err(|e| Failure::internal(format!("cannot decode the base program's ir.json: {e}")))?;
    Ok(Live { cell_name: checked.manifest.cell_name, ir, ir_hash: checked.ir_hash, granted: Vec::new(), native_platform: None, generation: Value::Null, base: None })
}

/// The capabilities a checked edited program declares: a hypothetical ceiling for verifying the
/// derived patch locally, never a grant. As in the checker and manifest, the last caps member
/// supplies it.
pub(super) fn ceiling(edited: &ProgramIr) -> &[String] {
    let FileKind::Program(items) = &edited.ast.kind else { unreachable!("checked full program") };
    items.iter().find_map(|item| match &item.kind {
        ItemKind::Cell { members, .. } => Some(members),
        _ => None,
    }).and_then(|members| members.iter().rev().find_map(|member| match &member.kind {
        CellMemberKind::Caps(caps) => Some(caps.as_slice()),
        _ => None,
    })).unwrap_or_default()
}

fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    let base = base(ctx, &args.pos[0])?;
    let edited = pipeline::check_file(ctx, &args.pos[1])?;
    let derivation = apply::derive(ctx, &base, &edited, args.get("--migrate"), "<derived-patch>", ceiling(&edited), None, None)?;
    if !ctx.json { return Ok(Success::verbatim(Value::Null, derivation.verified.source)); }
    let merged = derivation.verified.outcome.merged.as_ref().expect("verified");
    let mut result = json!({
        "cell_name": merged.manifest.cell_name,
        "base_ir_hash": base.ir_hash,
        "ir_hash": merged.ir_hash,
    });
    apply::report(&mut result, &derivation);
    result["text"] = derivation.verified.source.into();
    Ok(Success { result, human: None, verbatim: false, kept: Vec::new(), exit: crate::output::EXIT_OK })
}
