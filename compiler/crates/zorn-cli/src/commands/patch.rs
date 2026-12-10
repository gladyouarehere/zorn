//! `zorn patch <target> <patch.zorn> [...]`: verify, build the patch bundle and submit it.
//! Exit 0 on commit, 1 on verification errors (nothing submitted), 4 when the host refused the
//! patch at a gate or rolled it back, 3 when the target is not found or the transport fails.

use serde_json::{Value, json};

use super::{Command, connect};
use crate::args::{Args, Spec};
use crate::client::Client;
use crate::output::{Ctx, Failure, Outcome, Success};
use crate::pipeline::{self, Scratch};
use zorn_codegen_c::BundleReport;

pub const COMMAND: Command = Command {
    name: "patch",
    summary: "verify, build and apply a live patch",
    spec: Spec {
        usage: "zorn patch <target> <patch.zorn> [--probation-ticks N] [--deadline-ms N] [--snapshot full|none] [--grant caps] [--note TEXT]",
        valued: &["--probation-ticks", "--deadline-ms", "--snapshot", "--grant", "--note"],
        flags: &[],
        positional: (2, 2),
    },
    run,
};

pub(super) fn params(args: &Args, grants: &[String]) -> Result<Value, Failure> {
    let snapshot = args.get("--snapshot").unwrap_or("full");
    if !matches!(snapshot, "full" | "none") { return Err(Failure::usage("--snapshot needs full or none", args.usage)); }
    let probation = args.u64("--probation-ticks")?;
    let deadline = args.u64("--deadline-ms")?;
    let mut params = json!({"snapshot": snapshot, "grant": grants, "note": args.get("--note").unwrap_or("")});
    if let Some(n) = probation { params["probation_ticks"] = json!(n); }
    if let Some(n) = deadline { params["deadline_ms"] = json!(n); }
    Ok(params)
}

fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    let grants = args.list("--grant");
    let params = params(args, &grants)?;
    let (_, mut client) = connect(ctx, args)?;
    let live = zorn_cli::parameterized_call::fetch_live(&mut client)?;
    let verified = pipeline::verify(ctx, &live, &args.pos[1], &grants)?;
    submit(&mut client, &live, &verified, params)
}

/// A refusal names whether new code had been activated; a definite refusal without the field made
/// no change (`rolled_back: false`). An indeterminate one (DESIGN.md §7.8: the journal append or
/// sync had an unknown result) is neither a commit nor a rollback, so it gets no `rolled_back`
/// claim: the recovered history decides. A transport failure (exit 3) is never a refusal.
fn refusal_outcome(f: Failure) -> Failure {
    let indeterminate = f.details.get("indeterminate") == Some(&json!(true));
    if f.exit == crate::output::EXIT_REFUSED && !indeterminate && f.details.get("rolled_back").is_none() {
        return f.with_detail("rolled_back", json!(false));
    }
    f
}

pub(super) fn submit(client: &mut Client, live: &pipeline::Live, verified: &pipeline::Verified, params: Value) -> Outcome {
    let scratch = Scratch::new("patch")?;
    let report = pipeline::build_patch(live, verified, &scratch.0)?;
    deliver(client, live, report, pipeline::verified_facts(verified, live), params, scratch)
}

/// Sends a bundle already built in `scratch`, which must outlive the host's copy of the binary.
/// The caller adds any joint-native parameters; so_path, ir_hash and base_ir_hash are the bundle's.
pub(super) fn deliver(client: &mut Client, live: &pipeline::Live, report: BundleReport, mut facts: Value,
    mut params: Value, scratch: Scratch,
) -> Outcome {
    params["so_path"] = json!(report.binary);
    params["ir_hash"] = json!(report.manifest.ir_hash);
    params["base_ir_hash"] = json!(live.ir_hash);
    let reply = client.call("patch", params).map_err(|f| {
        refusal_outcome(f).with_detail("ir_hash", json!(report.manifest.ir_hash)).with_detail("base_ir_hash", json!(live.ir_hash))
    })?;
    drop(scratch);
    facts["bundle_hash"] = json!(report.bundle_hash);
    if let (Some(r), Some(h)) = (facts.as_object_mut(), reply.as_object()) {
        for (k, v) in h { r.insert(k.clone(), v.clone()); }
    }
    let human = format!("committed generation {} (from {}): #{} → #{}{}", facts["new_gen"], facts["old_gen"],
        live.ir_hash, report.manifest.ir_hash, if facts["migrated"] == json!(true) { ", state migrated" } else { "" });
    Ok(Success::with_human(facts, human))
}
