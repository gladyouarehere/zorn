use std::{collections::{BTreeMap, BTreeSet}, fs, path::Path, sync::OnceLock};

use zorn_ir::{ABI_VERSION, signature};
use zorn_syntax::{Diagnostic, Extern, FileKind, ItemKind, Mode, NamedType, Param, Primitive, Program, QName, Signature, Span, Token, TokenKind, Type, TypeKind, lex};
use serde::{Deserialize, de::value::{Error, StrDeserializer}};
use serde_json::json;

use crate::error;

const CALLING_CONVENTION: &str = "C";
const BASE: &[u8] = include_bytes!("../../../../runtime/platform/base.zornplatform.json");

fn native_type(ty: &TypeKind) -> bool {
    match ty {
        TypeKind::Primitive(_) => true,
        TypeKind::Handle(inner) => match &inner.kind {
            TypeKind::Named(n) if n.hash.is_none() => {
                let mut parts = n.name.split("::");
                parts.next().is_some_and(|p| identifier(p) && !reserved_native_name(p))
                    && parts.next().is_none_or(|p| identifier(p) && !reserved_native_name(p))
                    && parts.next().is_none()
            },
            _ => false,
        },
        _ => false,
    }
}

fn reserved_native_name(name: &str) -> bool {
    name.starts_with('_') || name.starts_with("zorn_") || name.starts_with("zn_") || matches!(name, "strcmp" |
        "size_t" | "uintptr_t" | "int8_t" | "int16_t" | "int32_t" | "int64_t" | "uint8_t" | "uint16_t" | "uint32_t" | "uint64_t" | "atomic_flag" |
        "auto" | "break" | "case" | "char" | "const" | "continue" | "default" | "do" | "double" |
        "else" | "enum" | "extern" | "float" | "for" | "goto" | "if" | "inline" | "int" | "long" |
        "register" | "restrict" | "return" | "short" | "signed" | "sizeof" | "static" | "struct" |
        "switch" | "typedef" | "union" | "unsigned" | "void" | "volatile" | "while")
}

#[derive(Debug, Clone)]
pub struct Platform {
    caps: BTreeSet<String>,
    imports: BTreeMap<String, Import>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    platform: String,
    abi_version: u32,
    caps: Vec<CatalogCap>,
    imports: Vec<CatalogImport>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CatalogCap {
    name: String,
    #[serde(rename = "doc")]
    _doc: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CatalogImport {
    name: String,
    sig: String,
    #[serde(deserialize_with = "Option::deserialize")]
    cap: Option<String>,
    params: Vec<CatalogParam>,
    ret: String,
    #[serde(rename = "doc")]
    _doc: String,
    #[serde(default)]
    run_once: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CatalogParam {
    mode: String,
    #[serde(rename = "type")]
    ty: String,
}

#[derive(Debug, Clone)]
struct Import {
    sig: String,
    cap: Option<String>,
    params: Vec<(Mode, TypeKind)>,
    ret: Option<TypeKind>,
    run_once: bool,
}

impl Platform {
    pub fn base() -> &'static Self {
        static PLATFORM: OnceLock<Platform> = OnceLock::new();
        PLATFORM.get_or_init(|| Self::parse(BASE).expect("invalid embedded platform catalog"))
    }

    /// The embedded `runtime/platform/base.zornplatform.json` bytes that externs are checked against.
    pub fn base_catalog() -> &'static [u8] {
        BASE
    }

    /// Extend the embedded platform only for an explicitly authorized standalone program.
    pub fn with_native(program: &Program) -> Result<Self, String> {
        let FileKind::Program(items) = &program.kind else { return Err("native imports require a complete program".into()) };
        let mut platform = Self::base().clone();
        platform.caps.insert("native".into());
        let mut count = 0usize;
        for item in items {
            let ItemKind::Extern(ext) = &item.kind else { continue };
            let sig = &ext.signature;
            if !sig.caps.as_deref().unwrap_or_default().iter().any(|c| c == "native") { continue; }
            let name = &sig.name.name;
            if sig.name.member.is_some() || !identifier(name) || reserved_native_name(name) {
                return Err(format!("invalid or reserved native import name {name:?}"));
            }
            if platform.imports.contains_key(name) {
                return Err(format!("native import {name} collides with another import"));
            }
            if ext.abi != "C" || !matches!(sig.caps.as_deref(), Some([cap]) if cap == "native") {
                return Err(format!("native import {name} must use extern \"C\" and caps [native]"));
            }
            if sig.params.len() > 127 || sig.params.iter().any(|p| !match (&p.ty.kind, p.mode) {
                (TypeKind::Str, Mode::In) | (TypeKind::Bytes, Mode::In | Mode::InOut) => true,
                (ty, Mode::Value | Mode::InOut) => native_type(ty),
                _ => false,
            })
                || sig.ret.as_ref().is_some_and(|t| !native_type(&t.kind)) {
                return Err(format!("unsupported native signature for {name}"));
            }
            let canonical = signature(sig);
            if canonical.len() > 4095 {
                return Err(format!("native signature for {name} exceeds the registry limit"));
            }
            count += 1;
            if count > 4096 { return Err("too many native imports".into()); }
            platform.imports.insert(name.clone(), Import {
                sig: canonical, cap: Some("native".into()), run_once: false,
                params: sig.params.iter().map(|p| (p.mode, p.ty.kind.clone())).collect(),
                ret: sig.ret.as_ref().map(|t| t.kind.clone()),
            });
        }
        Ok(platform)
    }


    pub fn load(path: &Path) -> Result<Self, String> {
        let with_path = |err| format!("{}: {err}", path.display());
        let bytes = fs::read(path).map_err(|err| with_path(err.to_string()))?;
        Self::parse(&bytes).map_err(with_path)
    }

    fn parse(bytes: &[u8]) -> Result<Self, String> {
        let catalog: Catalog = serde_json::from_slice(bytes).map_err(|err| err.to_string())?;
        if catalog.abi_version != ABI_VERSION {
            return Err(format!("unsupported platform ABI version {} (expected {ABI_VERSION})", catalog.abi_version));
        }
        if catalog.platform.trim().is_empty() {
            return Err("platform name must not be empty".into());
        }
        let mut caps = BTreeSet::new();
        for cap in catalog.caps {
            if !identifier(&cap.name) {
                return Err(format!("invalid capability name {:?}", cap.name));
            }
            if caps.contains(&cap.name) {
                return Err(format!("duplicate capability {}", cap.name));
            }
            caps.insert(cap.name);
        }
        let mut imports = BTreeMap::new();
        for import in catalog.imports {
            let (name, import) = import.validate(&caps)?;
            if imports.contains_key(&name) {
                return Err(format!("duplicate import {name}"));
            }
            imports.insert(name, import);
        }
        Ok(Self { caps, imports })
    }

    pub(crate) fn has_cap(&self, name: &str) -> bool {
        self.caps.contains(name)
    }

    pub(crate) fn check_extern(&self, ext: &Extern, name_span: &Span, run_once: bool, out: &mut Vec<Diagnostic>) {
        let name = &ext.signature.name.name;
        let Some(expected) = self.imports.get(name) else {
            let mut row = vec![0; name.len() + 1];
            let mut nearest: Vec<_> = self.imports.keys().map(|candidate| (distance(name, candidate, &mut row), candidate)).collect();
            nearest.sort_unstable();
            let suggestions: Vec<_> = nearest.into_iter().take(3).map(|(_, candidate)| candidate).collect();
            out.push(error("E_EXTERN_UNKNOWN", name_span, format!("platform does not provide import {name}"),
                json!({"name": name, "suggestions": suggestions})));
            return;
        };
        let found = signature(&ext.signature);
        if ext.abi == CALLING_CONVENTION && found == expected.sig {
            if expected.run_once && !run_once {
                out.push(error("E_EXTERN_RUN_ONCE", name_span, format!("import {name} is only available to run-once programs"),
                    json!({"name": name})));
            }
            return;
        }
        let caps = ext.signature.caps.as_deref().unwrap_or_default();
        let caps_match = caps == expected.cap.as_slice();
        // If only the capabilities differ, don't report a calling-signature error.
        if ext.abi != CALLING_CONVENTION || !expected.matches_shape(&ext.signature) {
            let message = if ext.abi != CALLING_CONVENTION {
                format!("import {name} must use the {CALLING_CONVENTION:?} ABI, not {:?}", ext.abi)
            } else {
                format!("signature of import {name} does not match the platform")
            };
            out.push(error("E_EXTERN_SIG_MISMATCH", name_span, message, json!({
                "name": name, "expected": expected.sig, "found": found,
                "expected_abi": CALLING_CONVENTION, "found_abi": ext.abi,
            })));
        }
        if !caps_match {
            out.push(error("E_EXTERN_CAP_MISMATCH", name_span, format!("capabilities of import {name} do not match the platform"),
                json!({"name": name, "expected": expected.cap.as_slice(), "found": caps})));
        }
    }
}

impl CatalogImport {
    fn validate(self, caps: &BTreeSet<String>) -> Result<(String, Import), String> {
        let Self { name, sig, cap, params, ret, run_once, .. } = self;
        if !identifier(&name) {
            return Err(format!("invalid import name {name:?}"));
        }
        if let Some(cap) = &cap {
            if !caps.contains(cap) {
                return Err(format!("import {name} references undeclared capability {cap:?}"));
            }
        }
        // The canonical signature renderer needs types, not source locations.
        let ty = |kind| Type { kind, span: Span { file: Default::default(), start: 0, end: 0,
            line: 1, col: 1, end_line: 1, end_col: 1 }, focus: None, cap_locations: None, parts: None, trivia: Default::default() };
        let value_kind = |spelling: &str| {
            if let Some(name) = spelling.strip_prefix("Handle<").and_then(|s| s.strip_suffix('>')) {
                let nominal = match name.split_once("::") {
                    Some((module, item)) => identifier(module) && identifier(item),
                    None => identifier(name),
                };
                nominal.then(|| TypeKind::Handle(Box::new(ty(TypeKind::Named(NamedType { name: name.into(), hash: None })))))
            } else {
                primitive(spelling)
            }
        };
        let mut canonical = Signature { name: QName { name, member: None }, params: Vec::with_capacity(params.len()),
            caps: cap.as_ref().map(|cap| vec![cap.clone()]), ret: None };
        for p in &params {
            let invalid = || format!("invalid parameter of import {}: {} {} (expected a by-value scalar or Handle<Nominal>, in str, in Bytes or inout Bytes)",
                canonical.name.name, p.mode, p.ty);
            let (mode, kind) = match (p.mode.as_str(), p.ty.as_str()) {
                ("in", "str") => (Mode::In, TypeKind::Str),
                ("in", "Bytes") => (Mode::In, TypeKind::Bytes),
                ("inout", "Bytes") => (Mode::InOut, TypeKind::Bytes),
                ("value", spelling) => (Mode::Value, value_kind(spelling).ok_or_else(invalid)?),
                _ => return Err(invalid()),
            };
            canonical.params.push(Param { mode, ty: ty(kind), name: String::new() });
        }
        if ret != "void" {
            canonical.ret = Some(ty(value_kind(&ret).ok_or_else(|| format!("invalid return type {ret:?} of import {}", canonical.name.name))?));
        }
        let expected = signature(&canonical);
        if sig != expected {
            return Err(format!("invalid signature of import {}: expected {expected:?}, found {sig:?}", canonical.name.name));
        }
        Ok((canonical.name.name, Import { sig, cap, run_once,
            params: canonical.params.into_iter().map(|p| (p.mode, p.ty.kind)).collect(),
            ret: canonical.ret.map(|ret| ret.kind),
        }))
    }
}

impl Import {
    fn matches_shape(&self, sig: &Signature) -> bool {
        let same_type = |expected: Option<&TypeKind>, found: Option<&TypeKind>| match (expected, found) {
            // The pointee is nominal; comments in its spelling aren't part of the ABI.
            (Some(TypeKind::Handle(a)), Some(TypeKind::Handle(b))) => a.kind == b.kind,
            _ => expected == found,
        };
        sig.name.member.is_none()
            && same_type(self.ret.as_ref(), sig.ret.as_ref().map(|ty| &ty.kind))
            && self.params.len() == sig.params.len()
            && self.params.iter().zip(&sig.params).all(|((mode, ty), p)| *mode == p.mode && same_type(Some(ty), Some(&p.ty.kind)))
    }
}

fn identifier(name: &str) -> bool {
    matches!(lex(name, "").0.as_slice(), [Token { kind: TokenKind::Ident(ident), .. }, _] if ident == name)
}

fn primitive(ty: &str) -> Option<TypeKind> {
    Primitive::deserialize(StrDeserializer::<Error>::new(ty)).ok().map(TypeKind::Primitive)
}

fn distance(name: &str, candidate: &str, row: &mut [usize]) -> usize {
    for (col, value) in row.iter_mut().enumerate() {
        *value = col;
    }
    for (i, b) in candidate.bytes().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, a) in name.bytes().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (diagonal + (a != b) as usize).min(1 + row[j].min(above));
            diagonal = above;
        }
    }
    row[name.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_provider_is_in_the_base_catalog() {
        let platform = Platform::base();
        assert!(platform.has_cap("desktop"));
        let import = platform.imports.get("zorn_desktop_submit").expect("desktop submit import");
        assert_eq!(import.cap.as_deref(), Some("desktop"));
        assert_eq!(import.sig,
            "fn zorn_desktop_submit(Handle<DesktopSession>, in Bytes, usize, usize, u64) caps [desktop] -> i64");
        assert_eq!(platform.imports["zorn_desktop_events"].params.len(), 4);
        assert!(!platform.has_cap("native"), "the managed catalog never admits project-native code");
    }
}
