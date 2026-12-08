use std::collections::BTreeMap;

use zorn_syntax::{CellMemberKind, Comment, FileKind, ItemKind, Trivia, fmt_expr};
use serde::{Deserialize, Deserializer, Serialize};

use crate::{ProgramIr, canonical, parse_json, qname, signature};

pub const ABI_VERSION: u32 = 1;

/// Live Schema IDL (§6). Finalization supplies program facts; the bundle builder
/// fills `target` and `trap_site_count` before embedding it. After hashing the
/// generated C, the builder sets `bundle_hash`, `binary`, and `build` for disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub abi_version: u32,
    pub compiler_version: String,
    pub target: Option<ManifestTarget>,
    pub cell_name: String,
    pub ir_hash: String,
    #[serde(deserialize_with = "nullable")]
    pub base_ir_hash: Option<String>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub bundle_hash: Option<String>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub binary: Option<String>,
    pub state_type: String,
    pub state_type_hash: String,
    pub state_size: u32,
    pub state_align: u32,
    pub caps: Vec<String>,
    pub imports: Vec<ManifestImport>,
    /// Keyed by full type hash, not by name.
    pub types: BTreeMap<String, ManifestType>,
    pub functions: BTreeMap<String, ManifestFunction>,
    pub invariants: Vec<ManifestInvariant>,
    pub trap_site_count: Option<u32>,
    #[serde(deserialize_with = "nullable")]
    pub migration: Option<Migration>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub build: Option<ManifestBuild>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestTarget {
    pub triple: String,
    pub pointer_width: u32,
    pub endian: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestBuild {
    pub cc: String,
    pub flags: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestImport {
    pub name: String,
    pub sig: String,
    #[serde(deserialize_with = "nullable")]
    pub cap: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestType {
    pub name: String,
    pub kind: String,
    pub copy: bool,
    pub size: u32,
    pub align: u32,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<ManifestField>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variants: Vec<String>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub elem: Option<String>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub payload_offset: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestField {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: String,
    pub type_hash: String,
    pub offset: u32,
    pub size: u32,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestFunction {
    pub sig: String,
    pub sig_hash: String,
    pub body_hash: String,
    pub caps: Vec<String>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestInvariant {
    pub index: u32,
    pub expr: String,
    pub body_hash: String,
}

/// Verified patch metadata. It affects the manifest, not `ir.json` or its hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lineage {
    pub base_ir_hash: String,
    pub migration: Option<Migration>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Migration {
    pub from_state_hash: String,
    pub to_state_hash: String,
    /// Conversions in dependency order. A step's position is its plan index.
    pub plan: Vec<MigrationStep>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MigrationStep {
    pub from_type: String,
    pub from: String,
    pub to_type: String,
    pub to: String,
    pub kind: MigrationKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MigrationKind {
    User,
    DerivedStruct,
    DerivedEnum,
    Array,
    Option,
    Arena,
    Seq,
    Handle,
    Identity,
}

// A nullable member must be present in the JSON; an optional member is omitted.
fn nullable<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    Option::deserialize(d)
}

fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

/// Encode a completed on-disk manifest as canonical JSON.
pub fn emit_manifest(manifest: &Manifest) -> Result<Vec<u8>, String> {
    validate_common(manifest)?;
    if !validate_artifact(manifest)? {
        return Err("disk manifest requires bundle_hash, binary and build".into());
    }
    let value = serde_json::to_value(manifest).map_err(|e| e.to_string())?;
    Ok(canonical(&value))
}

/// Encode the copy embedded in generated C, without disk-only artifact facts.
pub fn emit_embedded_manifest(manifest: &Manifest) -> Result<Vec<u8>, String> {
    validate_common(manifest)?;
    let mut value = serde_json::to_value(manifest).map_err(|e| e.to_string())?;
    let object = value.as_object_mut().expect("a manifest is a JSON object");
    for field in ["bundle_hash", "binary", "build"] {
        object.remove(field);
    }
    Ok(canonical(&value))
}

/// Parse a disk or embedded §6 manifest. This checks the IDL, not whether the
/// manifest agrees with the IR or whether the binary is safe to load.
pub fn parse_manifest(bytes: &[u8]) -> Result<Manifest, String> {
    let manifest = serde_json::from_value(parse_json(bytes)?).map_err(|e| e.to_string())?;
    validate_common(&manifest)?;
    validate_artifact(&manifest)?;
    Ok(manifest)
}

fn full_hash(value: &str, field: &str) -> Result<(), String> {
    if value.len() != 64 || !value.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(format!("{field} must be a full lowercase SHA-256 hash"));
    }
    Ok(())
}

fn validate_artifact(manifest: &Manifest) -> Result<bool, String> {
    match (&manifest.bundle_hash, &manifest.binary, &manifest.build) {
        (None, None, None) => Ok(false),
        (Some(hash), Some(binary), Some(_)) => {
            full_hash(hash, "bundle_hash")?;
            if *binary != format!("cell-{}.so", &hash[..16]) {
                return Err("binary must use the bundle_hash file name".into());
            }
            Ok(true)
        }
        _ => Err("bundle_hash, binary and build must all be present or all omitted".into()),
    }
}

fn validate_common(manifest: &Manifest) -> Result<(), String> {
    if manifest.abi_version != ABI_VERSION {
        return Err("unsupported manifest ABI version".into());
    }
    let target = manifest.target.as_ref().ok_or("manifest target is required")?;
    if target.triple.is_empty() || target.pointer_width != 64 || target.endian != "little" {
        return Err("manifest target must be LP64 little-endian".into());
    }
    if manifest.trap_site_count.is_none() {
        return Err("manifest trap_site_count is required".into());
    }
    full_hash(&manifest.ir_hash, "ir_hash")?;
    full_hash(&manifest.state_type_hash, "state_type_hash")?;
    if let Some(base) = &manifest.base_ir_hash {
        full_hash(base, "base_ir_hash")?;
    }
    let state = manifest.types.get(&manifest.state_type_hash).ok_or("state_type_hash is missing from types")?;
    if state.name != manifest.state_type || state.size != manifest.state_size || state.align != manifest.state_align {
        return Err("state metadata does not match the state type layout".into());
    }
    for (hash, ty) in &manifest.types {
        full_hash(hash, "types key")?;
        validate_layout_kind(ty)?;
        for field in &ty.fields {
            full_hash(&field.type_hash, "field type_hash")?;
            let layout = manifest.types.get(&field.type_hash).ok_or("field type_hash is missing from types")?;
            if layout.name != field.ty || layout.size != field.size
                || field.offset.checked_add(field.size).is_none_or(|end| end > ty.size)
            {
                return Err(format!("invalid layout for field {}.{}", ty.name, field.name));
            }
        }
    }
    validate_caps(&manifest.caps)?;
    if !manifest.imports.windows(2).all(|pair| pair[0].name < pair[1].name) {
        return Err("imports must be sorted by name and unique".into());
    }
    for function in manifest.functions.values() {
        full_hash(&function.sig_hash, "sig_hash")?;
        full_hash(&function.body_hash, "function body_hash")?;
        validate_caps(&function.caps)?;
    }
    for (index, invariant) in manifest.invariants.iter().enumerate() {
        if invariant.index as usize != index {
            return Err("invariants must be indexed in source order".into());
        }
        full_hash(&invariant.body_hash, "invariant body_hash")?;
    }
    if let Some(migration) = &manifest.migration {
        if manifest.base_ir_hash.is_none() || migration.to_state_hash != manifest.state_type_hash {
            return Err("migration requires a base_ir_hash and must target the state type".into());
        }
        full_hash(&migration.from_state_hash, "from_state_hash")?;
        for step in &migration.plan {
            full_hash(&step.from, "migration from")?;
            full_hash(&step.to, "migration to")?;
        }
        if !migration.plan.iter().any(|step| {
            step.from == migration.from_state_hash
                && step.to == migration.to_state_hash
                && step.to_type == manifest.state_type
        }) {
            return Err("migration plan lacks a root state conversion".into());
        }
    }
    Ok(())
}

fn validate_layout_kind(ty: &ManifestType) -> Result<(), String> {
    let (fields, variants, elem, count, payload) = match ty.kind.as_str() {
        "struct" => (true, false, false, false, false),
        "enum" => (false, true, false, false, false),
        "payload_enum" => (true, true, false, false, true),
        "array" => (false, false, true, true, false),
        "option" => (false, false, true, false, true),
        "handle" | "arena" | "seq" => (false, false, true, false, false),
        "primitive" | "bytes" | "string" => (false, false, false, false, false),
        _ => return Err(format!("unknown type layout kind {}", ty.kind)),
    };
    if fields == ty.fields.is_empty() || variants == ty.variants.is_empty()
        || elem != ty.elem.is_some() || count != ty.count.is_some()
        || payload != ty.payload_offset.is_some() || ty.count == Some(0)
        || ty.size == 0 || !ty.align.is_power_of_two() || ty.size % ty.align != 0
        || (matches!(ty.kind.as_str(), "seq" | "string") && (ty.copy || ty.size != crate::BYTES_SIZE || ty.align != 8))
    {
        return Err(format!("invalid {} layout for {}", ty.kind, ty.name));
    }
    // One field per payload variant, in variant order, each at the common payload offset (§10.6.3).
    if ty.kind == "payload_enum" {
        let mut names = ty.variants.iter();
        let ordered = ty.fields.iter().all(|f| names.any(|v| *v == f.name));
        let unique = ty.variants.iter().enumerate().all(|(i, v)| !ty.variants[..i].contains(v));
        if !ordered || !unique || ty.payload_offset.is_none_or(|at| at < 4)
            || ty.fields.iter().any(|f| Some(f.offset) != ty.payload_offset)
        {
            return Err(format!("invalid {} layout for {}", ty.kind, ty.name));
        }
    }
    Ok(())
}

fn validate_caps(caps: &[String]) -> Result<(), String> {
    if !caps.windows(2).all(|pair| pair[0] <= pair[1]) {
        return Err("caps must be sorted".into());
    }
    Ok(())
}

fn docs(trivia: &Trivia) -> Option<String> {
    let mut lines = trivia.leading.iter().chain(&trivia.trailing).filter_map(|comment| match comment {
        Comment::Doc(text) => Some(text.strip_prefix(' ').unwrap_or(text)),
        Comment::Line(_) => None,
    });
    let mut doc = lines.next()?.to_owned();
    for line in lines {
        doc.push('\n');
        doc.push_str(line);
    }
    Some(doc)
}

pub(crate) fn manifest(
    ir: &ProgramIr,
    ir_hash: &str,
    bodies: &BTreeMap<String, String>,
    lineage: Option<&Lineage>,
) -> Result<Manifest, String> {
    let FileKind::Program(items) = &ir.ast.kind else {
        return Err("a patch must be merged before building a manifest".into());
    };
    // A run-once program has an implicit cell with a placeholder state (DESIGN.md §10.6.1).
    let main = crate::main_block(items);
    let run_once_cell = crate::RUN_ONCE_CELL.to_string();
    let run_once_state = crate::RUN_ONCE_STATE.to_string();
    let no_members = Vec::new();
    let (cell_name, members) = match items.iter().find_map(|item| match &item.kind {
        ItemKind::Cell { name, members } => Some((name, members)),
        _ => None,
    }) {
        Some(cell) if main.is_none() => cell,
        None if main.is_some() => (&run_once_cell, &no_members),
        _ => return Err("a manifest requires exactly one cell or one main block".into()),
    };
    let state_name = match main {
        Some(_) => &run_once_state,
        None => members.iter().find_map(|member| match &member.kind {
            CellMemberKind::State(name) => Some(name),
            _ => None,
        }).ok_or("a manifest requires a cell state type")?,
    };
    let state = ir.types.get(state_name).ok_or("state type has no layout")?;
    let body_hash = |name: &str| bodies.get(name).cloned().ok_or_else(|| format!("missing body hash for {name}"));

    let mut caps = Vec::new();
    let mut invariants = Vec::new();
    for member in members {
        match &member.kind {
            CellMemberKind::Caps(names) => caps.clone_from(names),
            CellMemberKind::Invariant(expr) => {
                let index = u32::try_from(invariants.len()).map_err(|_| "too many invariants")?;
                invariants.push(ManifestInvariant {
                    index,
                    expr: fmt_expr(expr),
                    body_hash: body_hash(&format!("@{index}"))?,
                });
            }
            CellMemberKind::State(_) => {}
        }
    }
    if let Some(block) = main { caps = crate::main_caps(items, block); }
    caps.sort_unstable();

    let mut imports = Vec::new();
    let mut functions = BTreeMap::new();
    let mut type_decls = BTreeMap::new();
    for item in items {
        match &item.kind {
            ItemKind::Extern(import) => {
                let sig = &import.signature;
                let cap = match sig.caps.as_deref().unwrap_or_default() {
                    [] => None,
                    [cap] => Some(cap.clone()),
                    _ => return Err(format!("import {} has more than one capability", qname(&sig.name))),
                };
                imports.push(ManifestImport { name: qname(&sig.name), sig: signature(sig), cap });
            }
            ItemKind::Function(function) => {
                let sig = &function.signature;
                let name = qname(&sig.name);
                let mut caps = sig.caps.clone().unwrap_or_default();
                caps.sort_unstable();
                let entry = ManifestFunction {
                    sig: signature(sig),
                    sig_hash: ir.signatures.get(&name).cloned().ok_or_else(|| format!("missing signature hash for {name}"))?,
                    body_hash: body_hash(&name)?,
                    caps,
                    doc: docs(&item.trivia),
                };
                functions.insert(name, entry);
            }
            ItemKind::Struct(decl) => { type_decls.insert(decl.name.as_str(), item); }
            ItemKind::Enum(decl) => { type_decls.insert(decl.name.as_str(), item); }
            ItemKind::Cell { .. } | ItemKind::Main(_) | ItemKind::Import(_) => {}
        }
    }
    // Effectful built-ins lower to platform imports (DESIGN.md §§10.6.1, 10.6.5).
    for import in crate::builtin_imports(&ir.ast) {
        if !imports.iter().any(|i| i.name == import.name) {
            imports.push(ManifestImport { name: import.name.into(), sig: import.sig.into(), cap: Some(import.cap.into()) });
        }
    }
    imports.sort_unstable_by(|a, b| a.name.cmp(&b.name));

    let mut types = BTreeMap::new();
    for layout in ir.types.values().filter(|ty| !matches!(ty.name.as_str(), "str" | "void")) {
        let decl = type_decls.get(layout.name.as_str());
        let field_decls = decl.and_then(|item| match &item.kind {
            ItemKind::Struct(decl) => Some(decl.fields.as_slice()),
            _ => None,
        }).unwrap_or_default();
        let mut fields = Vec::with_capacity(layout.fields.len());
        for (index, field) in layout.fields.iter().enumerate() {
            let ty = ir.types.get(&field.ty).ok_or_else(|| format!("field type {} has no layout", field.ty))?;
            fields.push(ManifestField {
                name: field.name.clone(),
                ty: field.ty.clone(),
                type_hash: ty.type_hash.clone(),
                offset: field.offset,
                size: ty.size,
                doc: field_decls.get(index).and_then(|field| docs(&field.trivia)),
            });
        }
        types.insert(layout.type_hash.clone(), ManifestType {
            name: layout.name.clone(),
            kind: layout.kind.clone(),
            copy: layout.copy,
            size: layout.size,
            align: layout.align,
            doc: decl.and_then(|item| docs(&item.trivia)),
            fields,
            variants: layout.variants.clone(),
            elem: layout.elem.clone(),
            count: layout.count,
            payload_offset: layout.payload_offset,
        });
    }

    Ok(Manifest {
        abi_version: ABI_VERSION,
        compiler_version: env!("CARGO_PKG_VERSION").into(),
        target: None,
        cell_name: cell_name.clone(),
        ir_hash: ir_hash.into(),
        base_ir_hash: lineage.map(|lineage| lineage.base_ir_hash.clone()),
        bundle_hash: None,
        binary: None,
        state_type: state.name.clone(),
        state_type_hash: state.type_hash.clone(),
        state_size: state.size,
        state_align: state.align,
        caps,
        imports,
        types,
        functions,
        invariants,
        trap_site_count: None,
        migration: lineage.and_then(|lineage| lineage.migration.clone()),
        build: None,
    })
}
