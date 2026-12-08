use zorn_ir::{
    FinalIr, Lineage, ManifestBuild, ManifestTarget, Migration, MigrationKind, MigrationStep,
    ProgramIr, emit_embedded_manifest, emit_manifest, finalize, lower, parse_manifest,
};
use zorn_syntax::parse_program;
use serde_json::{Value, json};

fn program() -> ProgramIr {
    let (ast, diagnostics) = parse_program(
        r#"
/// State documentation.
/// Second line.
struct State {
    /// Whether a step may run.
    ready: bool,
    action: Action,
    opts: [Option<Handle<State>>; 2],
}

enum Action { Start, Stop }

cell demo {
    state: State;
    caps: [log, clock];
    invariant: (state.ready);
    invariant: true;
}

extern "C" fn zorn_sqrt_f64(value: f64) -> f64;
extern "C" fn zorn_log_str(in message: str) caps [log] -> void;

fn demo.init() -> State {
    return State { ready: true, action: Action::Start, opts: [None; 2] };
}

/// Runs one step.
fn demo.step(inout state: State, dt: f64) caps [log, clock] -> void {}
"#,
        "manifest.zorn",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let (mut ir, diagnostics) = lower(ast.unwrap());
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    for (slot, ty) in ir.expression_types.iter_mut().zip([
        "bool", "State", "bool", "State", "bool", "Action", "[Option<Handle<State>>; 2]",
        "Option<Handle<State>>",
    ]) {
        *slot = Some(ty.into());
    }
    ir
}

fn bundled(ir: &ProgramIr, lineage: Option<&Lineage>) -> FinalIr {
    let mut finalized = finalize(ir, lineage).unwrap();
    let manifest = &mut finalized.manifest;
    manifest.target = Some(ManifestTarget {
        triple: "x86_64-unknown-linux-gnu".into(),
        pointer_width: 64,
        endian: "little".into(),
    });
    manifest.trap_site_count = Some(4);
    manifest.bundle_hash = Some("a".repeat(64));
    manifest.binary = Some("cell-aaaaaaaaaaaaaaaa.so".into());
    manifest.build = Some(ManifestBuild { cc: "test cc".into(), flags: "-std=c17 -O2".into() });
    finalized
}

#[test]
fn disk_and_embedded_manifests_project_checked_program() {
    let ir = program();
    let unbuilt = finalize(&ir, None).unwrap();
    assert_eq!(unbuilt.manifest.trap_site_count, None);
    assert_eq!(unbuilt.manifest.target, None);
    assert!(emit_embedded_manifest(&unbuilt.manifest).is_err());

    let finalized = bundled(&ir, None);
    let manifest = &finalized.manifest;
    let disk = emit_manifest(manifest).unwrap();
    let embedded = emit_embedded_manifest(manifest).unwrap();
    let parsed = parse_manifest(&disk).unwrap();
    let embedded_parsed = parse_manifest(&embedded).unwrap();
    assert_eq!(parsed, *manifest);
    assert_eq!(emit_manifest(&parsed).unwrap(), disk);
    assert_eq!(emit_embedded_manifest(&embedded_parsed).unwrap(), embedded);
    assert!(emit_manifest(&embedded_parsed).is_err());

    let mut disk: Value = serde_json::from_slice(&disk).unwrap();
    let embedded_value: Value = serde_json::from_slice(&embedded).unwrap();
    assert_eq!(embedded, serde_json::to_vec(&embedded_value).unwrap());
    for key in ["bundle_hash", "binary", "build"] {
        assert!(disk.as_object_mut().unwrap().remove(key).is_some());
        assert!(embedded_value.get(key).is_none());
    }
    assert_eq!(disk, embedded_value);
    assert_eq!(disk["base_ir_hash"], Value::Null);
    assert_eq!(disk["migration"], Value::Null);
    assert_eq!(disk["trap_site_count"], 4);
    assert_eq!(disk["caps"], json!(["clock", "log"]));
    assert_eq!(disk["imports"], json!([
        {"name": "zorn_log_str", "sig": "fn zorn_log_str(in str) caps [log] -> void", "cap": "log"},
        {"name": "zorn_sqrt_f64", "sig": "fn zorn_sqrt_f64(f64) -> f64", "cap": null},
    ]));
    let step = &disk["functions"]["demo.step"];
    assert_eq!(step["sig"], "fn demo.step(inout State, f64) caps [clock, log] -> void");
    assert_eq!(step["caps"], json!(["clock", "log"]));
    assert_eq!(step["doc"], "Runs one step.");
    assert_eq!(step["sig_hash"].as_str().unwrap(), ir.signatures["demo.step"]);
    assert_eq!(step["body_hash"].as_str().unwrap(), finalized.fn_body_hashes["demo.step"]);
    let invariants = disk["invariants"].as_array().unwrap();
    assert_eq!(invariants.len(), 2);
    assert_eq!(invariants[0]["index"], 0);
    assert_eq!(invariants[0]["expr"], "state.ready");
    assert_eq!(invariants[1]["index"], 1);
    assert_eq!(invariants[1]["expr"], "true");
    assert_ne!(invariants[0]["body_hash"], invariants[1]["body_hash"]);
    let state = &disk["types"][manifest.state_type_hash.as_str()];
    assert_eq!(state["doc"], "State documentation.\nSecond line.");
    assert_eq!(state["fields"][0], json!({
        "name": "ready", "type": "bool", "type_hash": ir.types["bool"].type_hash,
        "offset": 0, "size": 1, "doc": "Whether a step may run."
    }));
    assert_eq!(state["fields"][2]["offset"], 8);
    assert_eq!(state["size"], 32);
    assert_eq!(state["align"], 4);
    let types = &disk["types"];
    let layout = |name: &str| &types[ir.types[name].type_hash.as_str()];
    assert_eq!(layout("Action")["variants"], json!(["Start", "Stop"]));
    assert_eq!(layout("[Option<Handle<State>>; 2]")["count"], 2);
    assert_eq!(layout("Option<Handle<State>>")["payload_offset"], 4);
    assert_eq!(layout("Handle<State>")["elem"], "State");
    assert!(manifest.types.values().all(|ty| !matches!(ty.name.as_str(), "str" | "void")));
}

#[test]
fn manifest_serializes_lp64_little_endian_and_rejects_other_targets() {
    let bundle = bundled(&program(), None);
    let bytes = emit_manifest(&bundle.manifest).unwrap();
    let manifest: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(manifest["target"], json!({
        "triple": "x86_64-unknown-linux-gnu", "pointer_width": 64, "endian": "little"
    }));
    for (field, invalid) in [("pointer_width", json!(32)), ("endian", json!("big"))] {
        let mut other = manifest.clone();
        other["target"][field] = invalid;
        assert!(parse_manifest(&serde_json::to_vec(&other).unwrap()).is_err(), "accepted {other}");
    }
}

#[test]
fn divergent_manifest_cannot_replace_or_override_ir() {
    let mut bundle = bundled(&program(), None);
    bundle.manifest.caps.clear();
    let bytes = emit_manifest(&bundle.manifest).unwrap();
    let projection = parse_manifest(&bytes).unwrap();
    assert_eq!(projection.ir_hash, bundle.ir_hash);
    assert!(zorn_ir::parse(&bytes).is_err());

    let mut mixed: Value = serde_json::from_slice(&bundle.ir_json).unwrap();
    mixed["manifest"] = serde_json::from_slice(&bytes).unwrap();
    assert!(zorn_ir::parse(&serde_json::to_vec(&mixed).unwrap()).is_err());

    let rebuilt = finalize(&zorn_ir::parse(&bundle.ir_json).unwrap(), None).unwrap();
    assert_eq!(rebuilt.ir_hash, projection.ir_hash);
    assert_eq!(rebuilt.manifest.caps, ["clock", "log"]);
}

#[test]
fn patch_manifest_carries_plan_without_changing_ir() {
    let ir = program();
    let unchanged = bundled(&ir, None);
    let state = &unchanged.manifest.state_type_hash;
    let lineage = Lineage {
        base_ir_hash: "b".repeat(64),
        migration: Some(Migration {
            from_state_hash: state.clone(),
            to_state_hash: state.clone(),
            plan: vec![MigrationStep {
                from_type: "State".into(), from: state.clone(),
                to_type: "State".into(), to: state.clone(), kind: MigrationKind::User,
            }],
        }),
    };
    let patched = bundled(&ir, Some(&lineage));
    assert_eq!(patched.ir_json, unchanged.ir_json);
    assert_eq!(patched.ir_hash, unchanged.ir_hash);
    let bytes = emit_manifest(&patched.manifest).unwrap();
    let mut patch = parse_manifest(&bytes).unwrap();
    assert_eq!(patch.base_ir_hash.take().as_deref(), Some(lineage.base_ir_hash.as_str()));
    assert_eq!(patch.migration.take(), lineage.migration);
    assert_eq!(patch, unchanged.manifest);
    let value: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(value["migration"]["plan"], json!([
        {"from_type": "State", "from": state, "to_type": "State", "to": state, "kind": "user"},
    ]));
}

#[test]
fn rejects_malformed_manifest_in_both_forms() {
    let finalized = bundled(&program(), None);
    let embedded = emit_embedded_manifest(&finalized.manifest).unwrap();
    let value: Value = serde_json::from_slice(&embedded).unwrap();
    for (field, invalid) in [
        ("trap_site_count", Value::Null),
        ("bundle_hash", json!("a".repeat(64))),
        ("ir_hash", json!("abcd0123")),
        ("generation", json!(1)),
    ] {
        let mut malformed = value.clone();
        malformed[field] = invalid;
        assert!(parse_manifest(&serde_json::to_vec(&malformed).unwrap()).is_err(), "accepted invalid {field}");
    }
    let mut missing_null = value;
    missing_null["imports"][1].as_object_mut().unwrap().remove("cap");
    assert!(parse_manifest(&serde_json::to_vec(&missing_null).unwrap()).is_err());

    let mut bad_layout = missing_null;
    bad_layout["imports"][1]["cap"] = Value::Null;
    bad_layout["types"][finalized.manifest.state_type_hash.as_str()]["fields"][0]["offset"] = json!(32);
    assert!(parse_manifest(&serde_json::to_vec(&bad_layout).unwrap()).is_err());

    let mut duplicate = b"{\"abi_version\":1,".to_vec();
    duplicate.extend_from_slice(&embedded[1..]);
    assert!(parse_manifest(&duplicate).is_err());

    let mut disk: Value = serde_json::from_slice(&emit_manifest(&finalized.manifest).unwrap()).unwrap();
    disk["binary"] = json!("../cell-aaaaaaaaaaaaaaaa.so");
    assert!(parse_manifest(&serde_json::to_vec(&disk).unwrap()).is_err());
}

#[test]
fn payload_enum_layouts_are_validated() {
    let bundle = bundled(&program(), None);
    let mut manifest: Value = serde_json::from_slice(&emit_manifest(&bundle.manifest).unwrap()).unwrap();
    let types = manifest["types"].as_object().unwrap();
    let (bool_hash, _) = types.iter().find(|(_, t)| t["name"] == "bool").unwrap();
    let reply = json!({
        "name": "Reply", "kind": "payload_enum", "size": 8, "align": 4, "copy": true, "payload_offset": 4,
        "variants": ["Ok", "Empty", "Err"],
        "fields": [
            {"name": "Ok", "type": "bool", "type_hash": bool_hash, "offset": 4, "size": 1},
            {"name": "Err", "type": "bool", "type_hash": bool_hash, "offset": 4, "size": 1},
        ],
    });
    manifest["types"]["c".repeat(64)] = reply.clone();
    let parse = |m: &Value| parse_manifest(&serde_json::to_vec(m).unwrap());
    parse(&manifest).unwrap_or_else(|e| panic!("{e}: {}", manifest["types"]));
    type Mutation = (&'static str, fn(&mut Value));
    let mutations: [Mutation; 6] = [
        ("no payload offset", |t| { t.as_object_mut().unwrap().remove("payload_offset"); }),
        ("offset inside the tag", |t| { t["payload_offset"] = json!(2); for f in t["fields"].as_array_mut().unwrap() { f["offset"] = json!(2); } }),
        ("field off the payload", |t| t["fields"][1]["offset"] = json!(5)),
        ("fields out of variant order", |t| t["fields"].as_array_mut().unwrap().reverse()),
        ("field without a variant", |t| t["fields"][0]["name"] = json!("Other")),
        ("duplicate variant", |t| t["variants"][1] = json!("Ok")),
    ];
    for (label, mutate) in mutations {
        let mut other = manifest.clone();
        mutate(&mut other["types"]["c".repeat(64)]);
        assert!(parse(&other).is_err(), "accepted {label}: {}", other["types"]["c".repeat(64)]);
    }
}
