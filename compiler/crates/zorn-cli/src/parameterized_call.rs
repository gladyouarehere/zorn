//! Reusable, generation-pinned pure entry calls.
use serde_json::{Value, json};
use crate::client::Client;
use crate::output::{Ctx, Failure, EXIT_DIAGNOSTICS};
use crate::pipeline::{self, Live, LiveBase, Scratch};
use crate::reuse_store;
use zorn_ir::{ProgramIr, qname, type_name};
use zorn_syntax::{CellMemberKind, FileKind, ItemKind, Mode, Signature};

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
        // Base-platform certificates are not evidence for a project-specific import registry.
        let store = store.as_ref().filter(|_| !granted.iter().any(|c| c == "native"));
        if let Some(cached) = store.and_then(|s| s.load(live_hash)) {
            let base = LiveBase { ir_json: cached.ir_json, source: cached.source, manifest: cached.manifest,
                certificates: cached.certificates, store: store.cloned() };
            return Ok(Live { cell_name: base.manifest.cell_name.clone(), ir: cached.ir, ir_hash: cached.ir_hash, granted,
                native_platform: None, generation: inspect["generation"].clone(), base: Some(Box::new(base)) });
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
        let native_platform = pipeline::standalone_platform(&granted, &ir.ast)?;
        let base = (native_platform.is_none() && reuse_store::enabled()).then(|| {
            let certificates = store.and_then(|store| certify(store, &ir, &local));
            Box::new(LiveBase { ir_json: local.ir_json, source: local.source, manifest: local.manifest,
                certificates, store: store.cloned() })
        });
        return Ok(Live { cell_name, ir, ir_hash, granted, native_platform, generation: inspect["generation"].clone(), base });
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
pub fn entry<'a>(ir: &'a ProgramIr, name: &str) -> Option<&'a Signature> {
    let FileKind::Program(items) = &ir.ast.kind else { return None };
    let (cell, state) = items.iter().find_map(|item| match &item.kind {
        ItemKind::Cell { name, members } => members.iter().find_map(|m| match &m.kind {
            CellMemberKind::State(s) => Some((name.as_str(), s)), _ => None,
        }), _ => None,
    })?;
    let member = name.strip_prefix(cell).and_then(|s| s.strip_prefix('.')).unwrap_or(name);
    if matches!(member, "init" | "step" | "destroy") { return None; }
    items.iter().find_map(|item| {
        let ItemKind::Function(f) = &item.kind else { return None };
        let sig = &f.signature;
        let first = sig.params.first()?;
        (sig.name.name == cell && sig.name.member.as_deref() == Some(member)
            && matches!(first.mode, Mode::In | Mode::InOut) && type_name(&first.ty) == *state).then_some(sig)
    })
}

/// One typed, by-value argument to a prepared pure entry.
#[derive(Clone, Copy, Debug)]
pub enum Argument { U64(u64), I64(i64) }

/// A qualified artifact owned by one host incarnation. Call `release` when finished.
pub struct PreparedCall {
    id: String,
    hash: String,
    generation: Value,
    types: Vec<String>,
}

impl PreparedCall {
    /// Fetch the live base, verify the entry, build and qualify it, and prepare it on the host.
    pub fn prepare(ctx: &mut Ctx, client: &mut Client, name: &str) -> Result<Self, Failure> {
        let live = fetch_live(client)?;
        Self::prepare_live(ctx, client, &live, name)
    }

    /// As `prepare`, using a base already fetched from this host.
    pub fn prepare_live(ctx: &mut Ctx, client: &mut Client, live: &Live, name: &str) -> Result<Self, Failure> {
        let bad = || Failure::new(EXIT_DIAGNOSTICS, "E_CALL_ARG",
            format!("{name} is not a parameterized pure entry"), json!({"entry": name}));
        let sig = entry(&live.ir, name).ok_or_else(bad)?;
        let params = &sig.params[1..];
        if sig.params[0].mode != Mode::In || !sig.caps.as_deref().unwrap_or_default().is_empty()
            || !sig.ret.as_ref().map(type_name).as_ref().is_some_and(|ty| live.ir.types.get(ty).is_some_and(|t| t.copy))
            || params.is_empty() || params.len() > 128 || params.iter().any(|p| p.mode != Mode::Value
                || !matches!(type_name(&p.ty).as_str(), "u64" | "i64")) {
            return Err(bad());
        }
        let types: Vec<String> = params.iter().map(|p| type_name(&p.ty)).collect();
        let named: Vec<(String, String)> = types.iter().enumerate()
            .map(|(i, ty)| (format!("arg{i}"), ty.clone())).collect();
        let mut source = format!("{}(in state", qname(&sig.name));
        for (name, _) in &named { source.push_str(", "); source.push_str(name); }
        source.push(')');
        let checked = zorn_check::check_parameterized_eval(&live.ir, &source, &named)
            .map_err(|ds| { ctx.extend(ds); Failure::diagnostics(&ctx.diagnostics) })?;
        ctx.extend(checked.diagnostics().iter().cloned());
        let scratch = Scratch::new("eval")?;
        let artifact = zorn_codegen_c::build_unit(&live.ir, &checked, live.platform(), &scratch.0,
            &zorn_codegen_c::BuildOptions::default()).map_err(pipeline::codegen_failure)?;
        let result = client.call("eval_prepare", json!({"so_path": artifact.so_path,
            "base_ir_hash": live.ir_hash, "base_generation": live.generation}))?;
        let id = result.get("unit_id").and_then(Value::as_str)
            .ok_or_else(|| Failure::internal("eval_prepare did not return a unit_id"))?.to_owned();
        Ok(Self { id, hash: live.ir_hash.clone(), generation: live.generation.clone(), types })
    }

    /// Execute against current state; the returned raw value preserves declaration order.
    pub fn run(&self, client: &mut Client, args: &[Argument], deadline: Option<u32>)
        -> Result<(Value, Option<Box<serde_json::value::RawValue>>), Failure> {
        if args.len() != self.types.len() || args.iter().zip(&self.types).any(|(arg, ty)|
            !matches!((arg, ty.as_str()), (Argument::U64(_), "u64") | (Argument::I64(_), "i64"))) {
            return Err(Failure::new(EXIT_DIAGNOSTICS, "E_CALL_ARG", "arguments do not match the entry signature", json!({})));
        }
        let values: Vec<Value> = args.iter().map(|arg| match arg {
            Argument::U64(n) => json!(n), Argument::I64(n) => json!(n),
        }).collect();
        let mut params = json!({"unit_id": self.id, "base_ir_hash": self.hash,
            "base_generation": self.generation, "args": values});
        if let Some(ms) = deadline { params["deadline_ms"] = json!(ms); }
        client.call_keeping("eval_run", params, "value")
    }

    /// Release the host's retained artifact.
    pub fn release(self, client: &mut Client) -> Result<(), Failure> {
        client.call("eval_release", json!({"unit_id": self.id})).map(|_| ())
    }
}
