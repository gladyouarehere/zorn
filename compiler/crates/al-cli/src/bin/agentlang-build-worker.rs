//! Private, one-shot compiler child, not an agent endpoint. The launcher supplies a clean
//! toolchain environment and a fresh private working directory per job (discard on failure).
//! Stdin: one JSON Job through EOF. Stdout: one bounded JSON reply. Only a successful build
//! publishes `candidate.albundle/`; its qualified binary is named by the manifest.

use std::io::{self, Read, Write};
use std::path::Path;
use std::process::ExitCode;

use al_cli::managed_wire::{Hash, RESPONSE_FRAME_LIMIT, SOURCE_LIMIT, encode_frame};
use al_cli::output::{Ctx, EXIT_DIAGNOSTICS, EXIT_REFUSED, Failure};
use al_cli::pipeline::{self, Live, Scratch};
use al_ir::FinalIr;
use al_syntax::{CellMemberKind, PatchItemKind};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const REPLY_LIMIT: usize = 8 << 20;
const BUNDLE: &str = "candidate.albundle";

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Job {
    Seed { source: String, granted: Vec<String>, build: bool },
    Patch { base_source: String, base_ir_hash: Hash, granted: Vec<String>, source: String, build: bool },
}

fn build_limit() -> Failure {
    Failure::new(EXIT_DIAGNOSTICS, "E_CC_FAILED", "worker frame exceeds job limit", json!({"reason":"build_limit"}))
}

fn check_size(ir: &FinalIr) -> Result<(), Failure> {
    if ir.source.len() <= SOURCE_LIMIT { return Ok(()); }
    Err(Failure::new(EXIT_REFUSED, "E_BAD_REQUEST", "canonical source exceeds 1 MiB", json!({"reason":"source_limit"})))
}

fn delta<'a>(ir: &'a FinalIr, granted: &[String]) -> Vec<&'a str> {
    let mut missing: Vec<_> = ir.manifest.caps.iter().filter(|c| !granted.contains(c)).map(String::as_str).collect();
    missing.sort_unstable();
    missing
}

fn frame(ctx: &Ctx, ok: bool, result: Option<Value>, error: Option<Value>) -> Result<Vec<u8>, Failure> {
    #[derive(Serialize)]
    struct Reply<'a> {
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        result: Option<Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<Value>,
        diagnostics: &'a [al_syntax::Diagnostic],
    }
    encode_frame(&Reply { ok, result, error, diagnostics: &ctx.diagnostics }, REPLY_LIMIT).map_err(|_| build_limit())
}

fn finish(ctx: &Ctx, ir: &FinalIr, added: &[&str], build: bool,
    compile: impl FnOnce(&Path) -> Result<al_codegen_c::BundleReport, Failure>) -> Result<Vec<u8>, Failure>
{
    let reply = frame(ctx, true, Some(json!({"cell":ir.manifest.cell_name, "ir_hash":ir.ir_hash,
        "state_type_hash":ir.manifest.state_type_hash, "added_caps":added})), None)?;
    if build {
        // Same filesystem as the final directory. Never expose a partly written bundle.
        let tmp = Path::new("candidate.tmp");
        std::fs::create_dir(tmp).map_err(|e| Failure::io(tmp, "create", &e))?;
        let stage = Scratch(tmp.to_owned());
        compile(&stage.0)?;
        std::fs::rename(&stage.0, BUNDLE).map_err(|e| Failure::io(BUNDLE, "publish", &e))?;
    }
    Ok(reply)
}

fn run(ctx: &mut Ctx) -> Result<Vec<u8>, Failure> {
    // The private request can contain both an escaped public patch and an escaped canonical base.
    let mut bytes = Vec::new();
    io::stdin().take(RESPONSE_FRAME_LIMIT as u64 + 1).read_to_end(&mut bytes).map_err(|e| Failure::io("stdin", "read", &e))?;
    if bytes.len() > RESPONSE_FRAME_LIMIT { return Err(build_limit()); }
    let job: Job = serde_json::from_slice(&bytes).map_err(|e| Failure::new(EXIT_REFUSED, "E_BAD_REQUEST", e.to_string(), json!({})))?;
    drop(bytes);
    let (program, granted, build, patch) = match job {
        Job::Seed { source, granted, build } => (source, granted, build, None),
        Job::Patch { base_source, base_ir_hash, granted, source, build } => (base_source, granted, build, Some((base_ir_hash, source))),
    };
    let ast = pipeline::parse_bytes(ctx, program.as_bytes(), if patch.is_some() { "<base>" } else { "<seed>" })?;
    let ir = pipeline::check(ctx, ast)?;
    let base = pipeline::finalize(&ir)?;
    check_size(&base)?;
    let missing = delta(&base, &granted);
    if !missing.is_empty() {
        return Err(Failure::new(EXIT_REFUSED, "E_CAP_NOT_GRANTED", "program requires capabilities outside durable grants", json!({"missing":missing})));
    }
    let Some((hash, source)) = patch else {
        return finish(ctx, &base, &[], build, |dir| pipeline::build(&ir, dir));
    };
    // verify_patch diagnoses the merged program, including any inherited warnings.
    ctx.diagnostics.clear();
    if hash.as_str() != base.ir_hash {
        return Err(Failure::new(EXIT_REFUSED, "E_PATCH_STALE_BASE", "base source does not match the proposal anchor",
            json!({"expected":base.ir_hash, "actual":hash})));
    }
    let ast = pipeline::parse_bytes(ctx, source.as_bytes(), "<patch>")?;
    let patch = pipeline::into_patch(ctx, ast)?;
    let live = Live { ir, cell_name: base.manifest.cell_name, ir_hash: base.ir_hash, granted, generation: Value::Null, base: None };
    // Only the last caps declaration replaces the base ceiling. This hypothetical extension
    // is for verification only; report the actual delta from the checked, merged manifest.
    let requested = patch.kind.items.iter().rev().find_map(|item| match &item.kind {
        PatchItemKind::Member(CellMemberKind::Caps(caps)) => Some(caps.as_slice()), _ => None,
    }).unwrap_or(&[]);
    let verified = pipeline::checked_patch(ctx, source, live.verify(&patch, requested))?;
    let merged = verified.outcome.merged.as_ref().expect("checked_patch requires a merged program");
    check_size(merged)?;
    finish(ctx, merged, &delta(merged, &live.granted), build, |dir| pipeline::build_patch(&live, &verified, dir))
}

fn main() -> ExitCode {
    let mut ctx = Ctx::new(true, None);
    let (reply, exit) = match run(&mut ctx) {
        Ok(reply) => (reply, 0),
        Err(e) => {
            let failure_frame = |ctx: &Ctx, e: Failure| {
                frame(ctx, false, None, Some(json!({"code":e.code, "message":e.message, "details":e.details})))
            };
            let exit = e.exit;
            match failure_frame(&ctx, e) {
                Ok(reply) => (reply, exit),
                Err(limit) => {
                    ctx.diagnostics.clear();
                    (failure_frame(&ctx, limit).expect("fixed limit error fits a frame"), EXIT_DIAGNOSTICS)
                }
            }
        }
    };
    if io::stdout().lock().write_all(&reply).is_err() { return ExitCode::FAILURE; }
    ExitCode::from(exit)
}
