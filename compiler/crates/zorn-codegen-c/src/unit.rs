//! Self-contained native eval and exec units (DESIGN.md §8.6).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};

use zorn_check::{CheckedUnit, Platform, UnitKind};
use zorn_ir::{ManifestImport, ProgramIr, qname, signature, type_name, visit_block_exprs};
use zorn_syntax::{CellMemberKind, Expr, ExprKind, FileKind, ItemKind, Mode};
use serde_json::json;

use crate::bundle::{build_profile, cc_failed, compile, sha256_hex, write_atomic};
use crate::generate::{PRAGMA_BLOCK, callee, canonical_program, entry_check, expression_slots, import_table, internal, trap_table};
use crate::lower::{FnLower, Param, Program, TrapSite};
use crate::{BuildOptions, CodegenError, CompilerProfile, CTypes, StackReport, SymbolReport, names};

#[derive(Debug, Clone)]
pub struct GeneratedUnit {
    pub c_source: String,
    pub trap_sites: Vec<TrapSite>,
    pub checked_functions: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct UnitReport {
    /// SHA-256 of the generated C.
    pub unit_hash: String,
    pub so_path: PathBuf,
    pub source_path: PathBuf,
    pub profile: CompilerProfile,
    pub flags: Vec<String>,
    pub cc_output: String,
    pub stack: Option<StackReport>,
    pub symbols: SymbolReport,
}

/// Registers the callees of the effectful built-ins whose platform imports have a slot: the
/// built-in names that are plain import calls (`println`, `arg_count`) and the imports that
/// `arg` calls directly. A user `extern` of the same import keeps its own entry.
pub(crate) fn builtin_callees(callees: &mut BTreeMap<String, crate::lower::Callee>, slot: impl Fn(&str) -> Option<usize>) {
    let value = |t: &str| (Mode::Value, t.to_string());
    let imports: [(&str, &str, Vec<(Mode, String)>, Option<&str>); 4] = [
        (zorn_ir::PRINTLN, zorn_ir::STDOUT_IMPORT, vec![(Mode::In, "str".into())], None),
        (zorn_ir::ARG_COUNT, zorn_ir::ARG_COUNT_IMPORT, vec![], Some("usize")),
        (zorn_ir::ARG_LEN_IMPORT, zorn_ir::ARG_LEN_IMPORT, vec![value("usize")], Some("usize")),
        (zorn_ir::ARG_BYTE_IMPORT, zorn_ir::ARG_BYTE_IMPORT, vec![value("usize"), value("usize")], Some("u8")),
    ];
    for (key, import, params, ret) in imports {
        let Some(slot) = slot(import) else { continue };
        let callee = crate::lower::Callee { c_name: names::fn_name(import), params, ret: ret.map(String::from), import: Some(slot) };
        if key == zorn_ir::ARG_COUNT {
            // `arg` also counts the arguments through the import itself.
            callees.entry(import.to_string()).or_insert_with(|| callee.clone());
        }
        callees.entry(key.to_string()).or_insert(callee);
    }
}

/// Lower a unit with exactly the user functions and imports reachable from its body. The
/// live definitions use canonical source spans, while wrapper sites refer to the submission.
pub fn generate_unit(live: &ProgramIr, unit: &CheckedUnit, platform: &Platform) -> Result<GeneratedUnit, CodegenError> {
    let (canon, live_source) = canonical_program(live, platform)?;
    let ir_json = zorn_ir::emit(&canon).map_err(internal)?;
    let base = sha256_hex(&ir_json);
    if base != unit.base_ir_hash() {
        return Err(CodegenError::new("E_INTERNAL", "unit and live IR were checked against different base generations",
            json!({"unit_base_ir_hash": unit.base_ir_hash(), "live_ir_hash": base})));
    }
    let FileKind::Program(items) = &canon.ast.kind else { return Err(internal("expected a live program")); };
    let (cell, state_ty) = items.iter().find_map(|i| {
        let ItemKind::Cell { name, members } = &i.kind else { return None; };
        let state = members.iter().find_map(|m| match &m.kind {
            CellMemberKind::State(ty) => Some(ty.as_str()),
            _ => None,
        })?;
        Some((name.as_str(), state))
    }).ok_or_else(|| internal("live program has no cell state"))?;

    let functions: BTreeMap<_, _> = items.iter().filter_map(|i| match &i.kind {
        ItemKind::Function(f) => Some((qname(&f.signature.name), (f, &i.span))),
        _ => None,
    }).collect();
    let mut pending = vec![unit.body()];
    let mut reachable = BTreeSet::new();
    while let Some(body) = pending.pop() {
        visit_block_exprs(body, |e| {
            if let ExprKind::Call(q, _) = &e.kind {
                let name = qname(q);
                let def = functions.get(&name);
                if reachable.insert(name) && let Some((f, _)) = def {
                    pending.push(&f.body);
                }
            }
        });
    }

    let externs: BTreeMap<_, _> = items.iter().filter_map(|i| {
        let ItemKind::Extern(e) = &i.kind else { return None; };
        let name = qname(&e.signature.name);
        reachable.contains(&name).then_some((name, &e.signature))
    }).collect();
    let mut imports = Vec::with_capacity(externs.len());
    let mut callees: BTreeMap<_, _> = externs.into_iter().map(|(name, sig)| {
        let c = callee(&name, sig, Some(imports.len()));
        imports.push(ManifestImport { name: name.clone(), sig: signature(sig), cap: sig.caps.as_ref().and_then(|caps| caps.first()).cloned() });
        (name, c)
    }).collect();
    for (name, (f, _)) in functions.iter().filter(|(name, _)| reachable.contains(*name)) {
        callees.insert(name.clone(), callee(name, &f.signature, None));
    }
    // Effectful built-ins lower to platform imports (DESIGN.md §§10.6.1, 10.6.5).
    for builtin in zorn_ir::EFFECT_BUILTINS.iter().filter(|b| reachable.contains(b.name)) {
        for import in builtin.imports {
            if !imports.iter().any(|i| i.name == import.name) {
                imports.push(ManifestImport { name: import.name.into(), sig: import.sig.into(), cap: Some(import.cap.into()) });
            }
        }
    }
    let import_slots: BTreeMap<String, usize> = imports.iter().enumerate().map(|(i, m)| (m.name.clone(), i)).collect();
    builtin_callees(&mut callees, |name| import_slots.get(name).copied());

    let ct = CTypes::with_extra(&canon.types, unit.new_types());
    let mut prog = Program { ct: &ct, source: &live_source, slots: expression_slots(items),
        expr_types: &canon.expression_types, callees, sites: Vec::new(), error: None };
    let mut prototypes = String::new();
    let mut bodies = String::new();
    let mut checked = Vec::new();
    for (name, (f, span)) in functions.iter().filter(|(name, _)| reachable.contains(*name)) {
        let c_name = names::fn_name(name);
        let params: Vec<_> = f.signature.params.iter().map(|p| Param {
            mode: p.mode, name: p.name.clone(), ty: type_name(&p.ty),
        }).collect();
        let ret = f.signature.ret.as_ref().map(type_name);
        let header = fn_header(&ct, &c_name, &params, ret.as_deref());
        let entry = prog.site(name, span, format!("fn {name}"));
        let body = FnLower::new(&mut prog, name, &canon.drops[name]).function(&params, ret.as_deref(), &f.body, entry);
        writeln!(prototypes, "{header};").unwrap();
        writeln!(bodies, "{header}\n{{\n{body}}}\n").unwrap();
        checked.push(c_name);
    }

    let (name, mode, kind, state_const, run_eval, run_exec) = match unit.kind() {
        UnitKind::Eval => ("<eval>", Mode::In, "ZORN_UNIT_EVAL", "const ", "zorn_g_run", "NULL"),
        UnitKind::Exec => ("<exec>", Mode::InOut, "ZORN_UNIT_EXEC", "", "NULL", "zorn_g_run"),
    };
    let ret = unit.result_type();
    let mut params = vec![Param { mode, name: "state".into(), ty: state_ty.into() }];
    params.extend(unit.parameters().iter().map(|(name, ty)| Param {
        mode: Mode::Value, name: name.clone(), ty: ty.clone(),
    }));
    prog.source = unit.source();
    prog.slots.clear();
    visit_block_exprs(unit.body(), |e: &Expr| { let n = prog.slots.len(); prog.slots.insert(e as *const Expr as usize, n); });
    prog.expr_types = unit.expression_types();
    let entry = prog.site(name, &unit.body().span, name.into());
    let header = fn_header(&ct, "zorn_g_unit", &params, ret);
    let body = FnLower::new(&mut prog, name, unit.drops()).function(&params, ret, unit.body(), entry);
    if let Some(error) = prog.error.take() { return Err(internal(format!("unit code generation failed: {error}"))); }
    let drop_helpers = prog.drop_helpers();
    let sites = prog.sites;
    writeln!(bodies, "{header}\n{{\n{body}}}\n").unwrap();
    checked.extend(["zorn_g_unit".into(), "zorn_g_run".into()]);

    let mut c = String::from(PRAGMA_BLOCK);
    c.push_str("#include \"zorn_rt.h\"\n\n");
    c.push_str(&ct.declarations());
    c.push_str(&prototypes);
    c.push_str(&drop_helpers);
    c.push_str(&bodies);
    if unit.parameters().is_empty() {
        writeln!(c, "static void zorn_g_run(zorn_ctx_t *ctx, {state_const}void *state, void *result_out)\n{{").unwrap();
    } else {
        c.push_str("static void zorn_g_run(zorn_ctx_t *ctx, const void *state, const zorn_unit_arg_t *args, void *result_out)\n{\n");
    }
    c.push_str(&entry_check(entry));
    let state = if mode == Mode::In && !ct.is_aggregate(state_ty) {
        format!("*(const {} *)state", ct.c(state_ty))
    } else { "state".into() };
    let args: String = unit.parameters().iter().enumerate()
        .map(|(i, (_, ty))| format!(", args[{i}].{ty}")).collect();
    match ret {
        Some(ty) if ct.is_aggregate(ty) => writeln!(c, "    zorn_g_unit(ctx, result_out, {state}{args});").unwrap(),
        Some(ty) => writeln!(c, "    *({} *)result_out = zorn_g_unit(ctx, {state}{args});", ct.c(ty)).unwrap(),
        None => writeln!(c, "    zorn_g_unit(ctx, {state}{args});").unwrap(),
    }
    c.push_str("}\n\n");
    let (types, type_count, result_type) = match ret {
        Some(ty) => {
            let (reflection, count) = ct.result_reflection(ty);
            c.push_str(&reflection);
            ("zorn_g_types", count, "0u")
        }
        None => ("NULL", 0, "UINT32_MAX"),
    };
    trap_table(&mut c, &sites);
    let import_table = import_table(&mut c, &imports);
    let cell = names::c_string(cell);
    let state_hash = &ct.layout(state_ty).type_hash;
    let source = names::c_string(unit.source());
    let parameterized = !unit.parameters().is_empty();
    if parameterized {
        writeln!(c, "\nstatic const uint8_t zorn_g_param_types[] = {{ {} }};",
            unit.parameters().iter().map(|(_, ty)| if ty == "u64" { "ZORN_UNIT_ARG_U64" } else { "ZORN_UNIT_ARG_I64" })
                .collect::<Vec<_>>().join(", ")).unwrap();
        c.push_str("\nstatic const zorn_param_unit_descriptor_t zorn_g_descriptor = {\n    .base = {\n");
    } else {
        c.push_str("\nstatic const zorn_unit_descriptor_t zorn_g_descriptor = {\n");
    }
    let descriptor_size = if parameterized { "zorn_param_unit_descriptor_t" } else { "zorn_unit_descriptor_t" };
    let run_eval = if parameterized { "NULL" } else { run_eval };
    writeln!(c, "    .abi_version = ZORN_RT_ABI_VERSION,
    .descriptor_size = sizeof({descriptor_size}),
    .kind = {kind},
    .cell_name = {cell},
    .base_ir_hash = \"{base}\",
    .state_type_hash = \"{state_hash}\",
    .source = {source},
    .types = {types},
    .type_count = {type_count}u,
    .result_type = {result_type},
    .trap_sites = zorn_g_sites,
    .trap_site_count = {}u,
    .imports = {import_table},
    .import_count = {}u,
    .run_eval = {run_eval},
    .run_exec = {run_exec},
    ", sites.len(), imports.len()).unwrap();
    if parameterized {
        writeln!(c, "    }},\n    .param_count = {}u,\n    .param_types = zorn_g_param_types,\n    .run_eval_params = zorn_g_run,\n}};", unit.parameters().len()).unwrap();
    } else {
        c.push_str("};\n");
    }
    let descriptor = if parameterized { "&zorn_g_descriptor.base" } else { "&zorn_g_descriptor" };
    writeln!(c, "\nconst zorn_unit_descriptor_t *zorn_unit_describe(void)
{{
    return {descriptor};
}}").unwrap();
    Ok(GeneratedUnit { c_source: c, trap_sites: sites, checked_functions: checked })
}

fn fn_header(ct: &CTypes, name: &str, params: &[Param], ret: Option<&str>) -> String {
    format!("static {} {name}({})", FnLower::c_return(ct, ret), FnLower::c_params(ct, params, ret))
}

/// Compile and qualify a REPL unit. Both files are named by the complete generated C hash
/// and published atomically in `out_dir`.
pub fn build_unit(live: &ProgramIr, unit: &CheckedUnit, platform: &Platform, out_dir: &Path, opts: &BuildOptions)
    -> Result<UnitReport, CodegenError>
{
    let generated = generate_unit(live, unit, platform)?;
    let unit_hash = sha256_hex(generated.c_source.as_bytes());
    let native = compile(&generated.c_source, None, &generated.checked_functions, "zorn_unit_describe", build_profile(opts)?, opts)?;
    let source_path = out_dir.join(format!("unit-{unit_hash}.c"));
    let so_path = out_dir.join(format!("unit-{unit_hash}.so"));
    let io = |e: std::io::Error| cc_failed(format!("cannot write the unit: {e}"), json!({"dir": out_dir}));
    fs::create_dir_all(out_dir).map_err(io)?;
    write_atomic(&source_path, generated.c_source.as_bytes()).map_err(io)?;
    native.publish(&so_path).map_err(io)?;
    Ok(UnitReport { unit_hash, so_path, source_path, profile: native.profile, flags: native.flags,
        cc_output: native.cc_output, stack: native.stack, symbols: native.symbols })
}
