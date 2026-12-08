//! `zorn verify <target> <patch.zorn> [--grant caps]`: dry-run a patch against the live
//! program. Nothing in the running process changes.

use serde_json::{Value, json};

use super::{Command, connect};
use crate::args::{Args, Spec};
use crate::client::Client;
use crate::output::{Ctx, Failure, Outcome, Success};
use crate::pipeline::{self, Live, LiveBase};
use zorn_cli::reuse_store;

pub const COMMAND: Command = Command {
    name: "verify",
    summary: "dry-run a patch against the live program",
    spec: Spec { usage: "zorn verify <target> <patch.zorn> [--grant caps]", valued: &["--grant"], flags: &[], positional: (2, 2) },
    run,
};

/// Fetches the running program's canonical IR and grants. Both come from separate requests, so
/// they are re-read until they describe the same generation.
///
/// When the user's cache holds a verified base for exactly the live `ir_hash`, the IR is not
/// fetched or decoded again (DESIGN.md §5.6, A90). After a fresh fetch the program is verified
/// once and recorded there, so later operations on the same live program reuse that work.
pub fn fetch_live(client: &mut Client) -> Result<Live, Failure> {
    let store = reuse_store::Store::open();
    for _ in 0..5 {
        let inspect = client.call("inspect", json!({"brief": true}))?;
        let granted: Vec<String> = inspect["caps"]["granted"].as_array()
            .map(|a| a.iter().filter_map(|c| c.as_str().map(String::from)).collect()).unwrap_or_default();
        let live_hash = inspect["ir_hash"].as_str().unwrap_or_default();
        if let Some(cached) = store.as_ref().and_then(|s| s.load(live_hash)) {
            let base = LiveBase { ir_json: cached.ir_json, source: cached.source, manifest: cached.manifest,
                certificates: cached.certificates, store: store.clone() };
            return Ok(Live { cell_name: base.manifest.cell_name.clone(), ir: cached.ir, ir_hash: cached.ir_hash, granted,
                generation: inspect["generation"].clone(), base: Some(Box::new(base)) });
        }
        let source = client.call("source", json!({"format": "ir"}))?;
        let ir_hash = source["ir_hash"].as_str().unwrap_or_default().to_string();
        if inspect["ir_hash"].as_str() != Some(ir_hash.as_str()) { continue; }
        let text = source["text"].as_str().unwrap_or_default();
        let ir = zorn_ir::parse(text.as_bytes())
            .map_err(|e| Failure::internal(format!("cannot decode the live program's ir.json: {e}")))?;
        let local = pipeline::finalize(&ir)?;
        if local.ir_hash != ir_hash {
            return Err(Failure::internal("the live ir.json does not reproduce the live ir_hash")
                .with_detail("live", json!(ir_hash)).with_detail("decoded", json!(local.ir_hash)));
        }
        let cell_name = local.manifest.cell_name.clone();
        let base = reuse_store::enabled().then(|| {
            let certificates = store.as_ref().and_then(|store| certify(store, &ir, &local));
            Box::new(LiveBase { ir_json: local.ir_json, source: local.source, manifest: local.manifest,
                certificates, store: store.clone() })
        });
        return Ok(Live { cell_name, ir, ir_hash, granted, generation: inspect["generation"].clone(), base });
    }
    Err(Failure::transport("the running program changed during every attempt to read it", json!({})))
}

/// Verify a freshly fetched live program completely and record it with its certificates.
fn certify(store: &reuse_store::Store, ir: &zorn_ir::ProgramIr, fin: &zorn_ir::FinalIr) -> Option<zorn_check::Certificates> {
    let mut checked = ir.clone();
    let (diagnostics, certificates, _) = zorn_check::check_program_reusing(&mut checked, zorn_check::Platform::base(),
        &zorn_check::Options::default(), None);
    if diagnostics.iter().any(|d| d.severity == zorn_syntax::diag::Severity::Error) || checked.expression_types != ir.expression_types {
        return None;
    }
    store.publish(&fin.ir_hash, &fin.ir_json, &fin.source, &fin.manifest, &ir.expression_types, Some(&certificates));
    Some(certificates)
}

pub fn human(v: &Value) -> String {
    format!("patch verifies: {} #{} → #{}{}", v["cell_name"].as_str().unwrap_or(""), v["base_ir_hash"].as_str().unwrap_or(""),
        v["ir_hash"].as_str().unwrap_or(""), if v["migrates"] == json!(true) { " (migrates state)" } else { "" })
}

fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    let (_, mut client) = connect(ctx, args)?;
    let live = fetch_live(&mut client)?;
    drop(client);
    let verified = pipeline::verify(ctx, &live, &args.pos[1], &args.list("--grant"))?;
    let mut result = pipeline::verified_facts(&verified, &live);
    result["generation"] = live.generation.clone();
    let text = human(&result);
    Ok(Success::with_human(result, text))
}
