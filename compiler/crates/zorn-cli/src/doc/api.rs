//! The function inventory behind `zorn doc functions`, derived from the compiler's own facts:
//! the built-in table of `zorn-check` (with the prose of [`super::notes`]), the public functions
//! of the shipped standard library composed exactly as a project importing it would compose them,
//! and the imports of the embedded base platform catalog that `extern` declarations are checked
//! against.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde_json::{Value, json};
use zorn_syntax::{Comment, FileKind, ItemKind, Mode, Program, ProjectUnit, Type, parse_modules, parse_type};

use super::notes;

/// Where a function comes from; also its sort rank after the name match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Origin {
    Builtin,
    Stdlib,
    Platform,
}

impl Origin {
    pub fn id(self) -> &'static str {
        match self {
            Origin::Builtin => "builtin",
            Origin::Stdlib => "stdlib",
            Origin::Platform => "platform",
        }
    }
}

/// One parameter of a call form.
#[derive(Debug, Clone)]
pub struct Param {
    pub name: String,
    pub mode: Mode,
    pub ty: String,
}

/// One accepted call form: parameters and result.
#[derive(Debug, Clone)]
pub struct Form {
    pub params: Vec<Param>,
    pub result: String,
}

/// A documented function.
#[derive(Debug, Clone)]
pub struct Function {
    /// The name a call uses: `seq_push`, `textmap::insert`, `zorn_clock_now_ns`.
    pub name: String,
    pub origin: Origin,
    pub forms: Vec<Form>,
    pub caps: Vec<String>,
    pub summary: String,
    pub restrictions: Vec<String>,
    /// Standard library: the library name that `import` names.
    pub library: Option<String>,
    /// Standard library: the manifest below the installed stdlib directory to list in `libraries`.
    pub manifest: Option<String>,
    /// Platform import: the declaration a program writes before calling it.
    pub declaration: Option<String>,
    /// The guide topic that teaches it.
    pub topic: Option<&'static str>,
}

pub fn mode_word(mode: Mode) -> &'static str {
    match mode {
        Mode::Value => "value",
        Mode::In => "in",
        Mode::InOut => "inout",
        Mode::Move => "move",
    }
}

impl Form {
    /// `name(inout s: Seq<T>, v: T) -> void`
    pub fn signature(&self, name: &str) -> String {
        let params: Vec<String> = self.params.iter().map(|p| match p.mode {
            Mode::Value => format!("{}: {}", p.name, p.ty),
            mode => format!("{} {}: {}", mode_word(mode), p.name, p.ty),
        }).collect();
        format!("{name}({}) -> {}", params.join(", "), self.result)
    }

    fn json(&self, name: &str) -> Value {
        json!({
            "signature": self.signature(name),
            "params": self.params.iter().map(|p| json!({"name": p.name, "mode": mode_word(p.mode), "type": p.ty})).collect::<Vec<_>>(),
            "result": self.result,
        })
    }
}

impl Function {
    pub fn json(&self) -> Value {
        json!({
            "name": self.name,
            "origin": self.origin.id(),
            "library": self.library,
            "manifest": self.manifest,
            "declaration": self.declaration,
            "forms": self.forms.iter().map(|f| f.json(&self.name)).collect::<Vec<_>>(),
            "caps": self.caps,
            "summary": self.summary,
            "restrictions": self.restrictions,
            "topic": self.topic,
        })
    }
}

/// Every documented function: built-ins, then the standard library by manifest, then the
/// platform imports, each in its source order. Callers sort for display.
pub fn functions() -> &'static [Function] {
    static ALL: OnceLock<Vec<Function>> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut all = builtins();
        all.extend(stdlib().functions.iter().cloned());
        all.extend(platform());
        all
    })
}

fn type_tokens(ty: &str) -> impl Iterator<Item = &str> {
    ty.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).filter(|t| !t.is_empty())
}

fn builtins() -> Vec<Function> {
    zorn_check::builtins::BUILTINS.iter().map(|b| {
        let note = notes::note_for(b.name);
        let forms: Vec<Form> = b.forms.iter().map(|f| Form {
            params: f.params.iter().zip(f.modes).map(|(&(name, ty), &mode)| Param { name: name.into(), mode, ty: ty.into() }).collect(),
            result: f.result.into(),
        }).collect();
        let mentions = |placeholder: &str| forms.iter().any(|f| {
            f.params.iter().any(|p| type_tokens(&p.ty).any(|t| t == placeholder)) || type_tokens(&f.result).any(|t| t == placeholder)
        });
        let mut restrictions: Vec<String> = note.map_or(&[][..], |n| n.restrictions).iter().map(|s| s.to_string()).collect();
        if mentions("T") {
            restrictions.push("`T` stands for the element type, inferred from the arguments or the expected type.".into());
        }
        if mentions("I") {
            restrictions.push("`I` stands for one integer type, shared by both operands and the result.".into());
        }
        Function {
            name: b.name.into(),
            origin: Origin::Builtin,
            forms,
            caps: zorn_ir::effect_builtin_named(b.name).map(|e| vec![e.cap.to_string()]).unwrap_or_default(),
            summary: note.map_or("", |n| n.summary).into(),
            restrictions,
            library: None,
            manifest: None,
            declaration: None,
            topic: note.map(|n| n.topic),
        }
    }).collect()
}

/// The handle types `Handle<Name>` that a type spelling mentions.
fn handle_names(ty: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = ty;
    while let Some(at) = rest.find("Handle<") {
        rest = &rest[at + "Handle<".len()..];
        let end = rest.find(['>', ',', '<']).unwrap_or(rest.len());
        let name = &rest[..end];
        if name.chars().next().is_some_and(|c| c.is_ascii_uppercase()) && !out.contains(&name) { out.push(name); }
    }
    out
}

fn platform() -> Vec<Function> {
    let catalog: Value = serde_json::from_slice(zorn_check::Platform::base_catalog()).expect("embedded platform catalog is JSON");
    let imports = catalog["imports"].as_array().cloned().unwrap_or_default();
    imports.iter().map(|import| {
        let name = import["name"].as_str().unwrap_or_default().to_string();
        let params: Vec<Param> = import["params"].as_array().map(Vec::as_slice).unwrap_or_default().iter().enumerate().map(|(i, p)| {
            let mode = match p["mode"].as_str() { Some("in") => Mode::In, Some("inout") => Mode::InOut, Some("move") => Mode::Move, _ => Mode::Value };
            Param { name: format!("p{i}"), mode, ty: p["type"].as_str().unwrap_or_default().into() }
        }).collect();
        let form = Form { params, result: import["ret"].as_str().unwrap_or("void").into() };
        let cap = import["cap"].as_str().map(str::to_string);
        let caps_clause = cap.as_ref().map(|c| format!(" caps [{c}]")).unwrap_or_default();
        let sig = form.signature(&name);
        let (head, result) = sig.rsplit_once(" -> ").unwrap_or((sig.as_str(), "void"));
        let declaration = format!("extern \"C\" fn {head}{caps_clause} -> {result};");
        let mut restrictions = Vec::new();
        let mut handles = Vec::new();
        for ty in form.params.iter().map(|p| p.ty.as_str()).chain([form.result.as_str()]) {
            for h in handle_names(ty) { if !handles.contains(&h) { handles.push(h); } }
        }
        for h in handles {
            restrictions.push(format!("`Handle<{h}>` needs a declared type named `{h}`, for example `struct {h} {{ unused: u8 }}`."));
        }
        if let Some(c) = &cap {
            restrictions.push(format!("Needs capability `{c}`: every function on the call path declares `caps [{c}]` (`E_CAP_MISSING`)."));
        }
        if import["run_once"].as_bool() == Some(true) {
            restrictions.push("Only in a run-once program, not in a cell (`E_EXTERN_RUN_ONCE`).".into());
        }
        Function {
            name,
            origin: Origin::Platform,
            forms: vec![form],
            caps: cap.into_iter().collect(),
            summary: import["doc"].as_str().unwrap_or_default().into(),
            restrictions,
            library: None,
            manifest: None,
            declaration: Some(declaration),
            topic: Some("extern"),
        }
    }).collect()
}

/// Every source and manifest of the shipped standard library, by path below `stdlib/`. The
/// toolchain installs the same files under `<prefix>/share/zorn/stdlib`; a test keeps this list
/// equal to the files in the source tree.
pub const STDLIB_FILES: &[(&str, &str)] = &[
    ("http/http.zorn", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../stdlib/http/http.zorn"))),
    ("http/http.zornproj", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../stdlib/http/http.zornproj"))),
    ("math3d/math3d.zornproj", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../stdlib/math3d/math3d.zornproj"))),
    ("math3d/matrix.zorn", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../stdlib/math3d/matrix.zorn"))),
    ("math3d/noise.zorn", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../stdlib/math3d/noise.zorn"))),
    ("math3d/quaternion.zorn", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../stdlib/math3d/quaternion.zorn"))),
    ("math3d/scalar.zorn", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../stdlib/math3d/scalar.zorn"))),
    ("math3d/vector.zorn", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../stdlib/math3d/vector.zorn"))),
    ("textmap/counts.zornproj", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../stdlib/textmap/counts.zornproj"))),
    ("textmap/map.zorn", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../stdlib/textmap/map.zorn"))),
    ("textmap/set-storage.zornproj", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../stdlib/textmap/set-storage.zornproj"))),
    ("textmap/set.zorn", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../stdlib/textmap/set.zorn"))),
    ("textmap/set.zornproj", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../stdlib/textmap/set.zornproj"))),
    ("textmap/strings.zornproj", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../stdlib/textmap/strings.zornproj"))),
];

fn stdlib_file(path: &str) -> Option<&'static str> {
    STDLIB_FILES.iter().find(|(p, _)| *p == path).map(|(_, text)| *text)
}

/// A public struct or enum of a standard library, for `zorn doc types`.
#[derive(Debug, Clone)]
pub struct LibraryType {
    pub name: String,
    pub library: String,
    pub manifest: String,
    /// `struct` or `enum`.
    pub kind: &'static str,
    /// Fields `(name, type)` of a struct, or variants `(name, payload type or "")` of an enum.
    pub members: Vec<(String, String)>,
    pub summary: String,
}

/// The composed standard library: public functions, public types and each library's program.
pub struct Stdlib {
    pub functions: Vec<Function>,
    pub types: Vec<LibraryType>,
    /// Each library manifest with its library name and composed program (for layouts).
    pub programs: Vec<(String, String, Program)>,
    /// Manifests that failed to compose, with the first diagnostic (a test asserts none).
    pub errors: Vec<(String, String)>,
}

fn normalize(dir: &str, rel: &str) -> String {
    let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    for part in rel.split('/') {
        match part {
            "" | "." => {}
            ".." => { parts.pop(); }
            p => parts.push(p),
        }
    }
    parts.join("/")
}

fn dir_of(path: &str) -> &str { path.rsplit_once('/').map_or("", |(d, _)| d) }

fn doc_comment(trivia: &zorn_syntax::Trivia) -> String {
    let lines: Vec<&str> = trivia.leading.iter().filter_map(|c| match c { Comment::Doc(s) => Some(s.trim()), Comment::Line(_) => None }).collect();
    lines.join(" ")
}

fn type_text(ty: &Option<Type>) -> String {
    ty.as_ref().map_or_else(|| "void".to_string(), zorn_ir::type_name)
}

/// Compose one library manifest the way a project that lists it and imports it would.
fn compose(manifest: &str) -> Result<(String, Program), String> {
    let empty = || ProjectUnit { name: None, members: Vec::new(), libraries: Vec::new(), commands: false, element_type: None };
    // Unit 0 is a root program that imports the library; unit 1 is the library itself.
    let mut units: Vec<ProjectUnit> = vec![ProjectUnit { libraries: vec![1], ..empty() }, empty()];
    let mut paths: Vec<String> = vec![String::new(), manifest.to_string()];
    let mut next = 1;
    let mut root_name = String::new();
    while next < paths.len() {
        let path = paths[next].clone();
        let text = stdlib_file(&path).ok_or_else(|| format!("{path} is not a shipped file"))?;
        let m: Value = serde_json::from_str(text).map_err(|e| format!("{path}: {e}"))?;
        let name = m["name"].as_str().ok_or_else(|| format!("{path}: library without a name"))?.to_string();
        if next == 1 { root_name = name.clone(); }
        let dir = dir_of(&path).to_string();
        let mut members = Vec::new();
        for source in m["sources"].as_array().map(Vec::as_slice).unwrap_or_default() {
            let member = normalize(&dir, source.as_str().unwrap_or_default());
            let text = stdlib_file(&member).ok_or_else(|| format!("{member} is not a shipped file"))?;
            members.push((member, text.as_bytes().to_vec()));
        }
        let mut libraries = Vec::new();
        for lib in m["libraries"].as_array().map(Vec::as_slice).unwrap_or_default() {
            let lib = normalize(&dir, lib.as_str().unwrap_or_default());
            let index = match paths.iter().position(|p| *p == lib) {
                Some(i) => i,
                None => {
                    paths.push(lib);
                    units.push(empty());
                    paths.len() - 1
                }
            };
            libraries.push(index);
        }
        let element_type = match m["element_type"].as_str() {
            Some(t) => Some(parse_type(t, &path).0.map(|ty| ty.kind).ok_or_else(|| format!("{path}: element_type {t:?}"))?),
            None => None,
        };
        units[next] = ProjectUnit { name: Some(name), members, libraries, commands: m["commands"].as_bool() == Some(true), element_type };
        next += 1;
    }
    units[0].members = vec![("doc.zorn".into(), format!("import {root_name};\n").into_bytes())];
    let (program, diagnostics) = parse_modules(&units, 0);
    match program {
        Some(p) if diagnostics.is_empty() => Ok((root_name, p)),
        _ => Err(diagnostics.first().map_or_else(|| "composition failed".into(), |d| format!("{}: {}", d.code, d.message))),
    }
}

/// The installed standard library, composed once.
pub fn stdlib() -> &'static Stdlib {
    static LIB: OnceLock<Stdlib> = OnceLock::new();
    LIB.get_or_init(|| {
        let mut out = Stdlib { functions: Vec::new(), types: Vec::new(), programs: Vec::new(), errors: Vec::new() };
        let manifests: Vec<&str> = STDLIB_FILES.iter().map(|(p, _)| *p).filter(|p| p.ends_with(".zornproj")).collect();
        let mut seen: BTreeMap<String, ()> = BTreeMap::new();
        for manifest in manifests {
            let (library, program) = match compose(manifest) {
                Ok(x) => x,
                Err(e) => { out.errors.push((manifest.to_string(), e)); continue; }
            };
            if seen.insert(library.clone(), ()).is_some() { continue; }
            let prefix = format!("{library}::");
            let FileKind::Program(items) = &program.kind else { continue };
            let import = format!("`import {library};` in a project whose manifest lists `\"libraries\":[\"{manifest}\"]` (copy `<prefix>/share/zorn/stdlib/{}` next to it).", dir_of(manifest));
            for item in items {
                match &item.kind {
                    ItemKind::Function(f) if f.public && f.signature.name.member.is_none() && f.signature.name.name.starts_with(&prefix) => {
                        let s = &f.signature;
                        let form = Form {
                            params: s.params.iter().map(|p| Param { name: p.name.clone(), mode: p.mode, ty: zorn_ir::type_name(&p.ty) }).collect(),
                            result: type_text(&s.ret),
                        };
                        let mut caps = s.caps.clone().unwrap_or_default();
                        caps.sort();
                        out.functions.push(Function {
                            name: s.name.name.clone(),
                            origin: Origin::Stdlib,
                            forms: vec![form],
                            caps,
                            summary: doc_comment(&item.trivia),
                            restrictions: vec![format!("Needs {import}")],
                            library: Some(library.clone()),
                            manifest: Some(manifest.to_string()),
                            declaration: None,
                            topic: Some("map"),
                        });
                    }
                    ItemKind::Struct(s) if s.public && s.name.starts_with(&prefix) => out.types.push(LibraryType {
                        name: s.name.clone(), library: library.clone(), manifest: manifest.to_string(), kind: "struct",
                        members: s.fields.iter().map(|f| (f.kind.0.clone(), zorn_ir::type_name(&f.kind.1))).collect(),
                        summary: doc_comment(&item.trivia),
                    }),
                    ItemKind::Enum(e) if e.public && e.name.starts_with(&prefix) => out.types.push(LibraryType {
                        name: e.name.clone(), library: library.clone(), manifest: manifest.to_string(), kind: "enum",
                        members: e.variants.iter().map(|v| match &v.kind {
                            zorn_syntax::VariantKind::Unit(n) => (n.clone(), String::new()),
                            zorn_syntax::VariantKind::Payload(p) => (p.name.clone(), zorn_ir::type_name(&p.payload)),
                        }).collect(),
                        summary: doc_comment(&item.trivia),
                    }),
                    _ => {}
                }
            }
            out.programs.push((manifest.to_string(), library, program));
        }
        out
    })
}

/// How well `name` matches a lowercase filter: 0 exact, 1 last-segment exact, 2 prefix,
/// 3 substring; `None` if it does not match.
pub fn rank(name: &str, filter: &str) -> Option<u8> {
    let lower = name.to_ascii_lowercase();
    let last = lower.rsplit("::").next().unwrap_or(&lower);
    if lower == filter { Some(0) }
    else if last == filter { Some(1) }
    else if lower.starts_with(filter) || last.starts_with(filter) { Some(2) }
    else if lower.contains(filter) { Some(3) }
    else { None }
}

/// The functions matching `filter` (by name, origin, library or capability), best match first:
/// exact name, then exact last segment, prefix, substring, then a match on origin, library or
/// capability; ties by origin (built-in, stdlib, platform) and name.
pub fn matching(filter: Option<&str>) -> Vec<&'static Function> {
    let filter = filter.map(|f| f.trim().to_ascii_lowercase()).filter(|f| !f.is_empty());
    let mut hits: Vec<(u8, &Function)> = functions().iter().filter_map(|f| match &filter {
        None => Some((4, f)),
        Some(q) => rank(&f.name, q).or_else(|| {
            let q = q.trim_end_matches("::");
            (f.origin.id() == q || f.library.as_deref() == Some(q) || f.caps.iter().any(|c| c == q)).then_some(4)
        }).map(|r| (r, f)),
    }).collect();
    hits.sort_by(|(ra, a), (rb, b)| ra.cmp(rb).then(a.origin.cmp(&b.origin)).then_with(|| a.name.cmp(&b.name)));
    hits.into_iter().map(|(_, f)| f).collect()
}

/// The function a call names exactly.
pub fn exact(name: &str) -> Option<&'static Function> {
    functions().iter().find(|f| f.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_has_a_note_and_every_note_a_builtin() {
        for b in zorn_check::builtins::BUILTINS {
            assert!(notes::note_for(b.name).is_some(), "built-in {} has no note", b.name);
        }
        for n in notes::NOTES {
            assert!(zorn_check::builtins::lookup(n.name).is_some(), "note {} names no built-in", n.name);
            assert!(super::super::topic(n.topic).is_some(), "note {}: topic {} does not exist", n.name, n.topic);
        }
    }

    #[test]
    fn the_standard_library_composes_and_lists_public_functions() {
        let lib = stdlib();
        assert!(lib.errors.is_empty(), "{:?}", lib.errors);
        assert!(lib.functions.iter().any(|f| f.name == "textmap::insert"));
        let insert = lib.functions.iter().find(|f| f.name == "textvalues::insert").expect("textvalues::insert");
        assert_eq!(insert.forms[0].signature(&insert.name), "textvalues::insert(inout map: textvalues::Map, move entry: textvalues::Entry) -> bool");
        let entry = lib.types.iter().find(|t| t.name == "textvalues::Entry").expect("textvalues::Entry");
        assert!(entry.members.iter().any(|(n, t)| n == "value" && t == "String"), "{:?}", entry.members);
        let counts = lib.types.iter().find(|t| t.name == "textmap::Entry").expect("textmap::Entry");
        assert!(counts.members.iter().any(|(n, t)| n == "value" && t == "u64"), "{:?}", counts.members);
    }

    #[test]
    fn platform_imports_carry_their_declaration() {
        let f = exact("zorn_files_read").expect("zorn_files_read");
        assert_eq!(f.declaration.as_deref(), Some("extern \"C\" fn zorn_files_read(p0: Handle<File>, inout p1: Bytes, p2: usize, p3: usize) caps [files] -> i64;"));
        assert!(f.restrictions.iter().any(|r| r.contains("struct File")));
        assert!(f.restrictions.iter().any(|r| r.contains("E_EXTERN_RUN_ONCE")));
        let sqrt = exact("zorn_sqrt_f64").expect("sqrt");
        assert_eq!(sqrt.declaration.as_deref(), Some("extern \"C\" fn zorn_sqrt_f64(p0: f64) -> f64;"));
        assert!(sqrt.caps.is_empty());
    }

    #[test]
    fn exact_names_sort_first() {
        let hits = matching(Some("seq_get"));
        assert_eq!(hits[0].name, "seq_get");
        let hits = matching(Some("insert"));
        assert!(hits.iter().take_while(|f| f.name.ends_with("::insert") || f.name == "insert").count() >= 3);
        assert!(matching(Some("zzzz-nothing")).is_empty());
        let println = exact("println").unwrap();
        assert_eq!(println.forms.len(), 2);
        assert_eq!(println.caps, ["stdout"]);
    }
}
