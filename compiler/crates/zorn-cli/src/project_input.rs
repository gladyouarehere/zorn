//! Local `.zornproj` input (DESIGN.md §10.1). Only the descriptor is UTF-8 here;
//! member bytes belong to the lexer.

use std::collections::{HashMap, HashSet, TryReserveError};
use std::ffi::CString;
use std::fmt::Display;
use std::fs::{File, Metadata};
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::PathBuf;
use std::rc::Rc;

use zorn_syntax::{ProjectUnit, TypeKind, parse_type};
use serde::Deserialize;
use serde_json::{json, value::RawValue};

use crate::native_project::NativeProject;
use crate::output::{EXIT_TARGET, EXIT_USAGE, Failure};

const FORMAT: &str = "zorn.project/v1";
/// A project that may name itself as a library and list the libraries it imports (DESIGN.md §10.6.6).
const FORMAT_V2: &str = "zorn.project/v2";
/// A project that may declare a version and the library versions it requires (DESIGN.md §10.6.9).
const FORMAT_V3: &str = "zorn.project/v3";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest<'a> {
    format: String,
    // Decode each entry at its own index, including errors on non-string values.
    #[serde(borrow)]
    sources: Vec<&'a RawValue>,
    #[serde(default, borrow)]
    name: Option<&'a RawValue>,
    #[serde(default, borrow)]
    libraries: Option<Vec<&'a RawValue>>,
    #[serde(default, deserialize_with = "present")]
    commands: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    element_type: Option<String>,
    #[serde(default, borrow, deserialize_with = "present")]
    version: Option<&'a RawValue>,
    #[serde(default, borrow, deserialize_with = "present")]
    requires: Option<Vec<&'a RawValue>>,
    #[serde(default, borrow, deserialize_with = "present")]
    native: Option<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NativeManifest<'a> {
    #[serde(borrow)]
    sources: Vec<&'a RawValue>,
    #[serde(borrow)]
    libraries: Vec<&'a RawValue>,
}

fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

/// One entry of a `requires` list: a library name and the version it must satisfy.
#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Requirement {
    pub name: String,
    pub version: String,
}

/// A decoded project manifest: member spellings, the library name, listed library paths, the
/// declared version and the required library versions.
pub(crate) struct Descriptor {
    pub sources: Vec<String>,
    pub name: Option<String>,
    pub libraries: Vec<String>,
    pub version: Option<String>,
    pub requires: Vec<Requirement>,
    pub commands: bool,
    pub element_type: Option<TypeKind>,
    pub native: Option<NativeProject>,
}

/// One program input: unit 0 is the program, every other unit a library (DESIGN.md §10.6.6).
pub struct Project {
    pub units: Vec<ProjectUnit>,
    /// Each unit's manifest: its label and bytes.
    pub manifests: Vec<(String, Vec<u8>)>,
    pub versions: Vec<Option<String>>,
    pub requires: Vec<Vec<Requirement>>,
    /// Trusted native inputs selected by the root project, never by its libraries.
    pub native: Option<NativeProject>,
}

fn invalid(path: &str, reason: &str, message: impl Display) -> Failure {
    Failure::new(EXIT_USAGE, "E_USAGE", format!("invalid project {path}: {message}"),
        json!({"path": path, "reason": reason}))
}

fn limit(path: &str, bound: &str, message: impl Display) -> Failure {
    invalid(path, "limit", message).with_detail("limit", bound.into())
}

fn spelled(part: &str) -> bool {
    !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// A library name is an identifier: it qualifies the library's declarations (`name::item`).
fn library_name(name: &str) -> bool {
    name.bytes().next().is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// `MAJOR.MINOR.PATCH`: three decimal numbers of 1–9 digits, without a sign or a leading zero.
fn parse_version(text: &str) -> Option<[u64; 3]> {
    let mut parts = text.split('.');
    let mut numbers = [0u64; 3];
    for number in &mut numbers {
        let part = parts.next()?;
        if part.is_empty() || part.len() > 9 || !part.bytes().all(|b| b.is_ascii_digit())
            || (part.len() > 1 && part.starts_with('0')) {
            return None;
        }
        *number = part.parse().ok()?;
    }
    parts.next().is_none().then_some(numbers)
}

/// A requirement holds for a version with the same major that is not older; for major 0 the minor
/// must match as well.
fn satisfies(found: [u64; 3], required: [u64; 3]) -> bool {
    found[0] == required[0] && (required[0] > 0 || found[1] == required[1]) && (found[1], found[2]) >= (required[1], required[2])
}

fn strings(path: &str, key: &str, raws: Vec<&RawValue>) -> Result<Vec<String>, Failure> {
    let mut names = Vec::new();
    names.try_reserve_exact(raws.len()).map_err(|e| allocation(path, e))?;
    for (index, raw) in raws.into_iter().enumerate() {
        names.push(serde_json::from_str(raw.get()).map_err(|_| {
            invalid(path, "schema", format_args!("{key}[{index}] must be a string")).with_detail("index", index.into())
        })?);
    }
    Ok(names)
}

fn duplicates<'a>(path: &str, key: &str, names: impl ExactSizeIterator<Item = &'a str>) -> Result<(), Failure> {
    let mut seen = HashSet::new();
    seen.try_reserve(names.len()).map_err(|e| allocation(path, e))?;
    for (index, name) in names.enumerate() {
        if !seen.insert(name) {
            return Err(invalid(path, "duplicate", format_args!("{key}[{index}] repeats {name}"))
                .with_detail("index", index.into()));
        }
    }
    Ok(())
}

pub(crate) fn descriptor(path: &str, bytes: &[u8]) -> Result<Descriptor, Failure> {
    let text = std::str::from_utf8(bytes).map_err(|e| invalid(path, "schema", e))?;
    // Serde also accepts positional arrays for a derived struct; the manifest is an object.
    if !text.trim_start().starts_with('{') {
        return Err(invalid(path, "schema", "expected a JSON object"));
    }
    let manifest: Manifest = serde_json::from_str(text).map_err(|e| invalid(path, "schema", e))?;
    let v2 = manifest.format == FORMAT_V2;
    let v3 = manifest.format == FORMAT_V3;
    if !v2 && !v3 && manifest.format != FORMAT {
        return Err(invalid(path, "schema", format_args!("expected format {FORMAT}, {FORMAT_V2} or {FORMAT_V3}")));
    }
    if !v2 && !v3 && (manifest.name.is_some() || manifest.libraries.is_some()) {
        return Err(invalid(path, "schema", format_args!("name and libraries require format {FORMAT_V2}")));
    }
    if manifest.commands.is_some() && !((v2 || v3) && manifest.name.is_some()) {
        return Err(invalid(path, "schema", "commands is only valid on a named library"));
    }
    if !v3 && (manifest.version.is_some() || manifest.requires.is_some()) {
        return Err(invalid(path, "schema", format_args!("version and requires require format {FORMAT_V3}")));
    }
    if manifest.native.is_some() && (!v3 || manifest.name.is_some()) {
        return Err(invalid(path, "schema", "native is only valid on a root format zorn.project/v3 program"));
    }
    let element_type = if let Some(name) = manifest.element_type {
        if manifest.name.is_none() {
            return Err(invalid(path, "schema", "element_type is only valid on a named library"));
        }
        if name.len() > 128 {
            return Err(limit(path, "element_type_bytes", "element_type exceeds 128 bytes"));
        }
        let invalid_type = || invalid(path, "schema", "element_type must name a scalar, Bytes, String or a concrete named type");
        let (ty, _) = parse_type(&name, path);
        let ty = ty.ok_or_else(invalid_type)?.kind;
        match &ty {
            TypeKind::Primitive(p) if name == p.spelling() => {}
            TypeKind::Bytes if name == "Bytes" => {}
            TypeKind::String if name == zorn_ir::STRING => {}
            TypeKind::Named(n) if n.name == name && n.hash.is_none() && name != "Element" => {}
            _ => return Err(invalid_type()),
        }
        Some(ty)
    } else { None };
    if manifest.sources.is_empty() {
        return Err(invalid(path, "schema", "expected at least one source"));
    }
    let sources = strings(path, "sources", manifest.sources)?;
    for (index, name) in sources.iter().enumerate() {
        if !name.strip_suffix(".zorn").is_some_and(|stem| stem.split('/').all(spelled)) {
            return Err(invalid(path, "path", format_args!("invalid .zorn path at sources[{index}]"))
                .with_detail("index", index.into()));
        }
    }
    duplicates(path, "sources", sources.iter().map(String::as_str))?;
    let name = match manifest.name {
        None => None,
        Some(raw) => {
            let name: String = serde_json::from_str(raw.get()).map_err(|_| invalid(path, "schema", "name must be a string"))?;
            if !library_name(&name) {
                return Err(invalid(path, "schema", "name must be an identifier ([A-Za-z_][A-Za-z0-9_]*)"));
            }
            Some(name)
        }
    };
    let libraries = strings(path, "libraries", manifest.libraries.unwrap_or_default())?;
    // A listed library is a relative manifest path that may leave the project through `..`.
    for (index, library) in libraries.iter().enumerate() {
        let valid = library.strip_suffix(".zornproj").is_some_and(|stem| {
            let mut parts = stem.rsplit('/');
            let leaf = parts.next().unwrap_or_default();
            spelled(leaf) && parts.all(|part| part == ".." || spelled(part))
        });
        if !valid {
            return Err(invalid(path, "path", format_args!("invalid .zornproj path at libraries[{index}]"))
                .with_detail("index", index.into()));
        }
    }
    duplicates(path, "libraries", libraries.iter().map(String::as_str))?;
    let version = match manifest.version {
        None => None,
        Some(raw) => {
            let version: String = serde_json::from_str(raw.get()).map_err(|_| invalid(path, "schema", "version must be a string"))?;
            if parse_version(&version).is_none() {
                return Err(invalid(path, "schema", "version must be MAJOR.MINOR.PATCH (three numbers of 1–9 digits)"));
            }
            Some(version)
        }
    };
    let mut requires = Vec::new();
    let raw_requires = manifest.requires.unwrap_or_default();
    requires.try_reserve_exact(raw_requires.len()).map_err(|e| allocation(path, e))?;
    for (index, raw) in raw_requires.into_iter().enumerate() {
        if !raw.get().starts_with('{') {
            return Err(invalid(path, "schema", "expected a requirement object").with_detail("index", index.into()));
        }
        let requirement: Requirement = serde_json::from_str(raw.get()).map_err(|_| {
            invalid(path, "schema", format_args!("requires[{index}] must be an object with name and version"))
                .with_detail("index", index.into())
        })?;
        if !library_name(&requirement.name) || parse_version(&requirement.version).is_none() {
            return Err(invalid(path, "schema", format_args!("requires[{index}] needs a library name and a MAJOR.MINOR.PATCH version"))
                .with_detail("index", index.into()));
        }
        requires.push(requirement);
    }
    duplicates(path, "requires", requires.iter().map(|r| r.name.as_str()))?;
    let native = if let Some(raw) = manifest.native {
        if !raw.get().trim_start().starts_with('{') {
            return Err(invalid(path, "schema", "native must be an object"));
        }
        let native: NativeManifest = serde_json::from_str(raw.get()).map_err(|e| invalid(path, "schema", e))?;
        if native.sources.len() > 256 || native.libraries.len() > 256 {
            return Err(limit(path, "native_entries", "native sources and libraries are limited to 256 entries each"));
        }
        let sources = strings(path, "native.sources", native.sources)?;
        for (index, source) in sources.iter().enumerate() {
            if source.len() > 4096 || !source.strip_suffix(".c").or_else(|| source.strip_suffix(".zorn")).is_some_and(|stem| {
                stem.split('/').all(|part| spelled(part) && !part.starts_with('-') && part.len() <= 255)
            }) {
                return Err(invalid(path, "path", format_args!("invalid native path at native.sources[{index}]"))
                    .with_detail("index", index.into()));
            }
        }
        duplicates(path, "native.sources", sources.iter().map(String::as_str))?;
        let libraries = strings(path, "native.libraries", native.libraries)?;
        for (index, library) in libraries.iter().enumerate() {
            if library.len() > 128 || !spelled(library) || library.starts_with('-') {
                return Err(invalid(path, "schema", format_args!("native.libraries[{index}] must be a bare library name"))
                    .with_detail("index", index.into()));
            }
        }
        duplicates(path, "native.libraries", libraries.iter().map(String::as_str))?;
        Some(NativeProject { sources: sources.into_iter().map(PathBuf::from).collect(), libraries, bindings: Vec::new() })
    } else { None };
    Ok(Descriptor { sources, name, libraries, version, requires, commands: manifest.commands.unwrap_or(false), element_type, native })
}

fn open_at(dir: &File, name: &str, flags: libc::c_int) -> io::Result<File> {
    let name = CString::new(name)?;
    let flags = flags | libc::O_PATH | libc::O_CLOEXEC | libc::O_NOFOLLOW;
    // SAFETY: dir and the NUL-terminated name live through openat; no creation flag needs a mode.
    let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags) };
    if fd < 0 { return Err(io::Error::last_os_error()); }
    // SAFETY: a successful openat returns a new descriptor owned by this File.
    Ok(unsafe { File::from_raw_fd(fd) })
}

// Pin each directory before looking up its child, and the leaf before opening it for I/O.
pub(crate) fn pin_regular(root: &File, mut name: &str) -> io::Result<(File, Metadata)> {
    let mut dir = root;
    let mut child;
    while let Some((part, rest)) = name.split_once('/') {
        child = open_at(dir, part, libc::O_DIRECTORY)?;
        dir = &child;
        name = rest;
    }
    let entry = open_at(dir, name, 0)?;
    let metadata = entry.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "expected a regular file"));
    }
    Ok((entry, metadata))
}

// O_PATH does not open a device or FIFO for I/O. Reopen only the pinned regular file.
pub(crate) fn open_pinned(entry: &File) -> io::Result<File> {
    File::open(format!("/proc/self/fd/{}", entry.as_raw_fd()))
}

const BYTE_QUOTA: &str = "ZORN_PROJECT_INPUT_BYTES";

fn input_resource(path: &str, reason: &str, kind: &str, message: impl Display) -> Failure {
    Failure::new(EXIT_TARGET, "E_INPUT_RESOURCE", format!("cannot read project input {path}: {message}"),
        json!({"path": path, "reason": reason, "kind": kind}))
}

pub fn allocation(path: &str, error: TryReserveError) -> Failure {
    input_resource(path, "resource", "memory", error)
}

pub(crate) fn input_io(path: &str, error: io::Error) -> Failure {
    match error.raw_os_error() {
        Some(libc::EMFILE | libc::ENFILE) => input_resource(path, "resource", "file_descriptors", error),
        Some(libc::ENOMEM) => input_resource(path, "resource", "memory", error),
        _ => Failure::io(path, "read", &error),
    }
}

pub(crate) fn at_index(mut failure: Failure, index: usize) -> Failure {
    if failure.code == "E_INPUT_RESOURCE" {
        failure = failure.with_detail("index", index.into());
    }
    failure
}

/// The byte quota is shared across the checkout or offline package inputs read by a command.
#[derive(Default)]
pub(crate) struct InputBudget {
    limit: Option<u64>,
    observed: u64,
}

impl InputBudget {
    pub(crate) fn from_env() -> Result<Self, Failure> {
        let limit = std::env::var_os(BYTE_QUOTA).map(|value| {
            value.to_str().filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|s| s.parse().ok()).ok_or_else(|| {
                    Failure::new(EXIT_USAGE, "E_USAGE", format!("{BYTE_QUOTA} needs a nonnegative byte count"),
                        json!({"variable": BYTE_QUOTA}))
                })
        }).transpose()?;
        Ok(Self { limit, observed: 0 })
    }

    pub(crate) fn read(&mut self, entry: &File, path: &str) -> Result<Vec<u8>, Failure> {
        self.read_at_most(entry, path, None)
    }

    /// Like `read`, but stop once the file holds more than `max` bytes: the result then has
    /// `max + 1` bytes and the caller reports its own bound.
    fn read_at_most(&mut self, entry: &File, path: &str, max: Option<usize>)
        -> Result<Vec<u8>, Failure>
    {
        let mut file = open_pinned(entry).map_err(|e| input_io(path, e))?;
        let mut scratch = [0; 64 * 1024];
        let mut bytes = Vec::new();
        loop {
            if max.is_some_and(|max| bytes.len() > max) {
                return Ok(bytes);
            }
            // Read only one byte beyond the limit, even if the file is larger or grew.
            let mut size = self.limit.map_or(scratch.len(), |limit| {
                limit.saturating_sub(self.observed).saturating_add(1).min(scratch.len() as u64) as usize
            });
            if let Some(max) = max {
                size = size.min((max - bytes.len()).saturating_add(1));
            }
            let n = match file.read(&mut scratch[..size]) {
                Ok(0) => return Ok(bytes),
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(input_io(path, e)),
            };
            self.observed = self.observed.checked_add(n as u64).ok_or_else(|| {
                input_resource(path, "representation", "input_bytes", "total byte count exceeds u64")
                    .with_detail("limit", u64::MAX.into())
            })?;
            if let Some(limit) = self.limit.filter(|&limit| self.observed > limit) {
                return Err(input_resource(path, "quota", "input_bytes", format_args!("byte quota of {limit} exceeded"))
                    .with_detail("limit", limit.into()).with_detail("observed", self.observed.into()));
            }
            let len = bytes.len() + n; // A Vec length fits in isize and n is at most scratch.len().
            if len > isize::MAX as usize {
                return Err(input_resource(path, "representation", "file_bytes", "file does not fit in a native buffer")
                    .with_detail("limit", (isize::MAX as usize).into()).with_detail("observed", len.into()));
            }
            bytes.try_reserve(n).map_err(|e| allocation(path, e))?;
            bytes.extend_from_slice(&scratch[..n]);
        }
    }
}

/// Returns the root project's `(diagnostic label, original bytes)` in manifest order.
/// The caller selects the manifest; no other program input is discovered or reopened.
#[cfg(test)]
pub fn read_project(path: &str) -> Result<Vec<(String, Vec<u8>)>, Failure> {
    let mut project = read_project_recorded(path, |_, _| {})?;
    Ok(std::mem::take(&mut project.units[0].members))
}

/// The selected manifest's directory spelling (including its separator) and leaf.
fn split(path: &str) -> (&str, &str) { path.split_at(path.rfind('/').map_or(0, |slash| slash + 1)) }

/// Read the program project at `path` and every library it lists, transitively. Unit 0 is the
/// program. A library is identified by its manifest file, so one reached through several paths is
/// read once; two different manifests with the same name are a conflict. Every declared
/// requirement is checked against the library it names.
pub fn read_project_recorded(
    path: &str, record: impl FnMut(&str, Metadata),
) -> Result<Project, Failure> {
    read_recorded(path, record, None)
}

/// Like [`read_project_recorded`], but the caller bounds the total member bytes by its own
/// memory budget: more gives `E_USAGE` with `details.limit: "source_bytes"` and the member index.
pub fn read_project_budgeted(
    path: &str, record: impl FnMut(&str, Metadata), source_budget: usize,
) -> Result<Project, Failure> {
    read_recorded(path, record, Some(source_budget))
}

fn read_recorded(
    path: &str, mut record: impl FnMut(&str, Metadata), source_budget: Option<usize>,
) -> Result<Project, Failure> {
    read_with_budgets(path, &mut InputBudget::from_env()?, source_budget, |path, metadata| {
        record(path, metadata);
        Ok(())
    })
}

pub(crate) fn read_with_budget(
    path: &str,
    budget: &mut InputBudget,
    record: impl FnMut(&str, Metadata) -> Result<(), Failure>,
) -> Result<Project, Failure> {
    read_with_budgets(path, budget, None, record)
}

fn read_with_budgets(
    path: &str,
    budget: &mut InputBudget,
    source_budget: Option<usize>,
    mut record: impl FnMut(&str, Metadata) -> Result<(), Failure>,
) -> Result<Project, Failure> {
    let (parent, leaf) = split(path);
    let root = File::options().read(true).custom_flags(libc::O_PATH | libc::O_DIRECTORY)
        .open(if parent.is_empty() { "." } else { parent }).map_err(|e| input_io(path, e))?;
    let mut reader = Reader {
        project: Project { units: Vec::new(), manifests: Vec::new(), versions: Vec::new(), requires: Vec::new(), native: None },
        files: HashMap::new(),
        budget,
        sources: source_budget.map(|limit| SourceBudget { limit, remaining: limit }),
        record: &mut record,
    };
    let entry = pin_regular(&root, leaf).map_err(|e| input_io(path, e))?;
    let (_, libraries) = reader.unit(&root, parent, path, entry)?;
    if reader.project.units[0].name.is_some() {
        return Err(invalid(path, "library", "a library is not a complete program; import it from a program project"));
    }
    let mut names: HashMap<String, usize> = HashMap::new();
    // Read each unit's listed neighbors in order, then visit pending lists in the existing
    // last-discovered-first order. The first spelling of a shared library owns its diagnostics.
    let mut pending = vec![(0usize, Rc::new(root), parent.to_owned(), libraries)];
    while let Some((unit, dir, dir_label, libraries)) = pending.pop() {
        let mut edges = HashSet::new();
        let manifest = &reader.project.manifests[unit].0;
        edges.try_reserve(libraries.len()).map_err(|e| allocation(manifest, e))?;
        let mut linked = Vec::new();
        linked.try_reserve_exact(libraries.len()).map_err(|e| allocation(manifest, e))?;
        for (index, library) in libraries.into_iter().enumerate() {
            let (lib_parent, lib_leaf) = split(&library);
            let label = format!("{dir_label}{library}");
            let io = |e| at_index(input_io(&label, e), index);
            let subdir = if lib_parent.is_empty() { None }
                else { Some(open_dir(&dir, lib_parent.trim_end_matches('/')).map_err(io)?) };
            let lib_dir = subdir.as_ref().unwrap_or(&dir);
            let entry = pin_regular(lib_dir, lib_leaf).map_err(io)?;
            let id = (entry.1.dev(), entry.1.ino());
            let lib = if let Some(&known) = reader.files.get(&id) { known } else {
                let lib_label = format!("{dir_label}{lib_parent}");
                let (lib, libraries) = reader.unit(lib_dir, &lib_label, &label, entry)
                    .map_err(|e| {
                        // A member's own list index takes precedence over the incoming library edge.
                        if e.details.get("index").is_some() { e } else { at_index(e, index) }
                    })?;
                let Some(name) = reader.project.units[lib].name.as_deref() else {
                    return Err(invalid(&reader.project.manifests[unit].0, "library",
                        format_args!("libraries[{index}] {label} names no library")).with_detail("index", index.into()));
                };
                if let Some(&other) = names.get(name) {
                    return Err(invalid(&label, "conflict",
                        format_args!("another library manifest is also named {name}"))
                        .with_detail("name", name.into())
                        .with_detail("other", reader.project.manifests[other].0.clone().into()));
                }
                names.try_reserve(1).map_err(|e| at_index(allocation(&label, e), index))?;
                names.insert(name.to_owned(), lib);
                if !libraries.is_empty() {
                    let lib_dir = match subdir {
                        Some(dir) => Rc::new(dir),
                        None => Rc::clone(&dir),
                    };
                    pending.try_reserve(1).map_err(|e| at_index(allocation(&label, e), index))?;
                    pending.push((lib, lib_dir, lib_label, libraries));
                }
                lib
            };
            let manifest = &reader.project.manifests[unit].0;
            let Some(name) = reader.project.units[lib].name.as_deref() else {
                return Err(invalid(manifest, "library", "a listed manifest is the root program").with_detail("index", index.into()));
            };
            if !edges.insert(lib) {
                return Err(invalid(manifest, "duplicate", format_args!("libraries[{index}] repeats library {name}"))
                    .with_detail("index", index.into()));
            }
            linked.push(lib);
        }
        reader.project.units[unit].libraries = linked;
    }
    check_versions_by_name(&reader.project, &names)?;
    Ok(reader.project)
}

/// A caller's bound on the total member bytes of one program input.
struct SourceBudget {
    limit: usize,
    remaining: usize,
}

struct Reader<'r, R> {
    project: Project,
    files: HashMap<(u64, u64), usize>,
    budget: &'r mut InputBudget,
    sources: Option<SourceBudget>,
    record: &'r mut R,
}

impl<R: FnMut(&str, Metadata) -> Result<(), Failure>> Reader<'_, R> {
    /// Read one pinned manifest and its ordered members into a new unit.
    fn unit(&mut self, dir: &File, parent: &str, path: &str, (entry, metadata): (File, Metadata))
        -> Result<(usize, Vec<String>), Failure>
    {
        let bytes = self.budget.read(&entry, path)?;
        drop(entry);
        let descriptor = descriptor(path, &bytes)?;
        let mut native = descriptor.native;
        if let Some(config) = &mut native {
            for (index, source) in config.sources.iter_mut().enumerate() {
                let name = source.to_str().expect("validated native path");
                let label = format!("{parent}{name}");
                let (entry, metadata) = pin_regular(dir, name).map_err(|e| at_index(input_io(&label, e), index))?;
                if name.ends_with(".zorn") {
                    let bytes = self.budget.read(&entry, &label).map_err(|e| at_index(e, index))?;
                    config.bindings.push((label.clone(), bytes));
                }
                (self.record)(&label, metadata).map_err(|e| at_index(e, index))?;
                *source = std::fs::canonicalize(&label).map_err(|e| at_index(input_io(&label, e), index))?;
            }
        }
        let id = (metadata.dev(), metadata.ino());
        (self.record)(path, metadata)?;
        let mut members = Vec::new();
        members.try_reserve_exact(descriptor.sources.len()).map_err(|e| allocation(path, e))?;
        for (index, name) in descriptor.sources.into_iter().enumerate() {
            let label = format!("{parent}{name}");
            let (entry, metadata) = pin_regular(dir, &name)
                .map_err(|e| at_index(input_io(&label, e), index))?;
            let cap = self.sources.as_ref().map(|sources| sources.remaining);
            let bytes = self.budget.read_at_most(&entry, &label, cap).map_err(|e| at_index(e, index))?;
            if let Some(sources) = &mut self.sources {
                if bytes.len() > sources.remaining {
                    return Err(limit(path, "source_bytes", format_args!("sources exceed {} bytes at index {index}", sources.limit))
                        .with_detail("index", index.into()));
                }
                sources.remaining -= bytes.len();
            }
            (self.record)(&label, metadata).map_err(|e| at_index(e, index))?;
            members.push((label, bytes));
        }
        let project = &mut self.project;
        project.units.try_reserve(1).and_then(|()| project.manifests.try_reserve(1))
            .and_then(|()| project.versions.try_reserve(1))
            .and_then(|()| project.requires.try_reserve(1))
            .and_then(|()| self.files.try_reserve(1)).map_err(|e| allocation(path, e))?;
        let index = project.units.len();
        if index == 0 { project.native = native; }
        project.units.push(ProjectUnit { name: descriptor.name, members, libraries: Vec::new(),
            commands: descriptor.commands, element_type: descriptor.element_type });
        project.manifests.push((path.to_owned(), bytes));
        project.versions.push(descriptor.version);
        project.requires.push(descriptor.requires);
        self.files.insert(id, index);
        Ok((index, descriptor.libraries))
    }
}

/// Every requirement names a library of this program input whose declared version satisfies it.
pub(crate) fn check_versions(project: &Project) -> Result<(), Failure> {
    let mut names = HashMap::new();
    names.try_reserve(project.units.len()).map_err(|e| allocation(&project.manifests[0].0, e))?;
    for (index, unit) in project.units.iter().enumerate().skip(1) {
        if let Some(name) = &unit.name { names.insert(name.as_str(), index); }
    }
    check_versions_by_name(project, &names)
}

fn check_versions_by_name<K: std::borrow::Borrow<str> + Eq + std::hash::Hash>(
    project: &Project, names: &HashMap<K, usize>,
) -> Result<(), Failure> {
    for (index, requirements) in project.requires.iter().enumerate() {
        for requirement in requirements {
            let library = names.get(requirement.name.as_str()).copied();
            let declared = library.map(|i| project.versions[i].as_deref());
            let (reason, found) = match declared {
                None => ("missing", None),
                Some(None) => ("unversioned", None),
                Some(Some(version)) if parse_version(version).zip(parse_version(&requirement.version))
                    .is_some_and(|(found, required)| satisfies(found, required)) => continue,
                Some(Some(version)) => ("incompatible", Some(version)),
            };
            return Err(Failure::new(EXIT_USAGE, "E_LIBRARY_VERSION",
                format!("library {} is {reason}: {} required", requirement.name, requirement.version),
                json!({"path": project.manifests[index].0, "name": requirement.name, "required": requirement.version,
                    "found": found, "reason": reason, "library": library.map(|i| &project.manifests[i].0)})));
        }
    }
    Ok(())
}

/// Open a relative directory path one component at a time, refusing links like a member path.
fn open_dir(root: &File, path: &str) -> io::Result<File> {
    let mut parts = path.split('/');
    let mut dir = open_at(root, parts.next().unwrap_or_default(), libc::O_DIRECTORY)?;
    for part in parts { dir = open_at(&dir, part, libc::O_DIRECTORY)?; }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::{EXIT_DIAGNOSTICS, EXIT_TARGET};
    use crate::pipeline::Scratch;
    use std::fs::{self, FileTimes};
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::Path;
    use std::sync::mpsc;
    use std::time::{Duration, UNIX_EPOCH};

    fn manifest(path: &Path, names: impl serde::Serialize) {
        fs::write(path, serde_json::to_vec(&json!({"sources": names, "format": FORMAT})).unwrap()).unwrap();
    }

    fn read(path: &Path) -> Result<Vec<(String, Vec<u8>)>, Failure> {
        read_project(path.to_str().unwrap())
    }

    fn usage(path: &Path, reason: &str, index: Option<usize>) -> Failure {
        let e = read(path).unwrap_err();
        assert_eq!((e.code.as_str(), e.exit), ("E_USAGE", EXIT_USAGE), "{e:?}");
        assert_eq!(e.details["path"], json!(path));
        assert_eq!(e.details["reason"], reason);
        assert_eq!(e.details.get("index").cloned(), index.map(|i| json!(i)));
        e
    }

    fn assert_io(e: Failure, path: &Path) {
        assert_eq!((e.code.as_str(), e.exit), ("E_IO", EXIT_TARGET), "{e:?}");
        assert_eq!(e.details["path"], json!(path));
    }

    #[test]
    fn native_manifest_is_root_only_and_rejects_unsafe_inputs() {
        let parse = |format: &str, native: serde_json::Value| descriptor("test.zornproj",
            &serde_json::to_vec(&json!({"format": format, "sources": ["a.zorn"], "native": native})).unwrap());
        let valid = json!({"sources": ["src/math.c"], "libraries": ["m", "SDL2"]});
        let project = parse(FORMAT_V3, valid.clone()).unwrap();
        assert_eq!(project.native.unwrap().sources, vec![PathBuf::from("src/math.c")]);
        assert!(parse(FORMAT_V2, valid.clone()).is_err());
        let named = json!({"format": FORMAT_V3, "sources": ["a.zorn"], "name": "lib", "native": valid});
        assert!(descriptor("lib.zornproj", &serde_json::to_vec(&named).unwrap()).is_err());
        for source in ["../bad.c", "/bad.c", "-bad.c", "dir/-bad.c", "dir//bad.c", "bad.o"] {
            assert!(parse(FORMAT_V3, json!({"sources": [source], "libraries": []})).is_err(), "{source}");
        }
        for library in ["-Wl,foo", "a/b", "lib.so", ""] {
            assert!(parse(FORMAT_V3, json!({"sources": [], "libraries": [library]})).is_err(), "{library}");
        }
        for native in [json!(null), json!([]), json!({"sources": []}), json!({"sources": [], "libraries": [], "extra": 1})] {
            assert!(parse(FORMAT_V3, native).is_err());
        }
    }

    #[test]
    fn native_sources_are_selected_from_the_root_without_symlinks() {
        let tmp = Scratch::new("native-project").unwrap();
        let manifest = tmp.0.join("app.zornproj");
        fs::write(tmp.0.join("app.zorn"), "").unwrap();
        fs::write(tmp.0.join("source.c"), "").unwrap();
        fs::write(tmp.0.join("binding.zorn"), "header(\"time.h\");").unwrap();
        fs::write(&manifest, serde_json::to_vec(&json!({
            "format": FORMAT_V3, "sources": ["app.zorn"],
            "native": {"sources": ["source.c", "binding.zorn"], "libraries": ["m"]}
        })).unwrap()).unwrap();
        let project = read_project_recorded(manifest.to_str().unwrap(), |_, _| {}).unwrap();
        let native = project.native.unwrap();
        assert_eq!(native.sources, vec![fs::canonicalize(tmp.0.join("source.c")).unwrap(), fs::canonicalize(tmp.0.join("binding.zorn")).unwrap()]);
        assert_eq!(native.bindings[0].1, b"header(\"time.h\");");
        fs::remove_file(tmp.0.join("source.c")).unwrap();
        symlink("app.zorn", tmp.0.join("source.c")).unwrap();
        assert!(read_project_recorded(manifest.to_str().unwrap(), |_, _| {}).is_err());
    }

    #[test]
    fn ordered_nested_sources_keep_their_bytes_and_selected_parent() {
        let tmp = Scratch::new("project-input").unwrap();
        let root = tmp.0.join("project");
        let selected = tmp.0.join("selected");
        fs::create_dir_all(root.join("Queue-1/_ops")).unwrap();
        symlink(&root, &selected).unwrap(); // The selected manifest's parent may be a link.
        assert_ne!(std::env::current_dir().unwrap(), root);
        let path = selected.join("work.zornproj");
        let bad = b"// hi\n\xff";
        fs::write(root.join("Queue-1/_ops/Z_9.zorn"), bad).unwrap();
        fs::write(root.join("a.zorn"), b"// no newline").unwrap();
        manifest(&path, ["Queue-1/_ops/Z_9.zorn", "a.zorn"]);
        let members = read(&path).unwrap();
        let label = selected.join("Queue-1/_ops/Z_9.zorn");
        assert_eq!(members[0], (label.to_str().unwrap().to_owned(), bad.to_vec()));
        assert_eq!(members[1], (selected.join("a.zorn").to_str().unwrap().to_owned(), b"// no newline".to_vec()));
        let (_, diagnostics) = zorn_syntax::parse_project(members);
        let e = Failure::diagnostics(&diagnostics);
        assert_eq!((e.code.as_str(), e.exit), ("E_LEX_INVALID_UTF8", EXIT_DIAGNOSTICS));
        assert_eq!(diagnostics[0].span.file.as_ref(), label.to_str().unwrap());
        assert_eq!(diagnostics[0].span.start, 6);
    }

    #[test]
    fn searchable_directories_need_not_be_listable() {
        let tmp = Scratch::new("project-search").unwrap();
        let root = tmp.0.join("project");
        let nested = root.join("nested");
        fs::create_dir_all(&nested).unwrap();
        let path = root.join("work.zornproj");
        manifest(&path, ["nested/a.zorn"]);
        fs::write(nested.join("a.zorn"), b"// source").unwrap();
        for dir in [&nested, &root] { fs::set_permissions(dir, fs::Permissions::from_mode(0o100)).unwrap(); }
        let result = read(&path);
        for dir in [&root, &nested] { fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap(); }
        assert_eq!(result.unwrap()[0].1, b"// source");
    }

    #[test]
    fn only_the_two_required_keys_and_supported_format_are_accepted() {
        let tmp = Scratch::new("project-schema").unwrap();
        let path = tmp.0.join("work.zornproj");
        for bytes in [
            b"".as_slice(), b"{", b"{}", b"null", b"\xff",
            br#"["zorn.project/v1",["a.zorn"]]"#,
            br#"{"format":"zorn.project/v1"}"#,
            br#"{"sources":["a.zorn"]}"#,
            br#"{"format":"zorn.project/v4","sources":["a.zorn"]}"#,
            br#"{"format":"zorn.project/v1","sources":["a.zorn"],"name":"lib"}"#,
            br#"{"format":"zorn.project/v1","sources":["a.zorn"],"libraries":[]}"#,
            br#"{"format":"zorn.project/v2","sources":["a.zorn"],"name":"1lib"}"#,
            br#"{"format":"zorn.project/v2","sources":["a.zorn"],"name":7}"#,
            br#"{"format":"zorn.project/v2","sources":["a.zorn"],"libraries":"x.zornproj"}"#,
            br#"{"format":1,"sources":["a.zorn"]}"#,
            br#"{"format":"zorn.project/v1","sources":"a.zorn"}"#,
            br#"{"format":"zorn.project/v1","sources":["a.zorn"],"extra":0}"#,
            br#"{"format":"zorn.project/v1","format":"zorn.project/v1","sources":["a.zorn"]}"#,
            br#"{"format":"zorn.project/v1","sources":["a.zorn"],"\u0073ources":["b.zorn"]}"#,
            br#"{"format":"zorn.project/v1","sources":["a.zorn"]} {}"#,
            b"{\"format\":\"zorn.project/v1\",\"sources\":[\"\xff.zorn\"]}",
        ] {
            fs::write(&path, bytes).unwrap();
            usage(&path, "schema", None);
        }
        manifest(&path, json!(["missing.zorn", 42]));
        usage(&path, "schema", Some(1));
    }

    #[test]
    fn invalid_spellings_and_decoded_duplicates_precede_member_io() {
        let tmp = Scratch::new("project-paths").unwrap();
        let path = tmp.0.join("work.zornproj");
        for bad in ["", "/a.zorn", "./a.zorn", "p/../a.zorn", "p//a.zorn", "p/a.zorn/", "p\\a.zorn",
            "p/.zorn", "a.ZORN", "a.zornproj", "a.zorn/b.zorn", "a*.zorn", "a b.zorn", "x\0.zorn", "é.zorn"] {
            manifest(&path, ["missing.zorn", bad]);
            usage(&path, "path", Some(1));
        }
        fs::write(&path, br#"{"format":"zorn.project/v1","sources":["a.zorn","\u0061.zorn"]}"#).unwrap();
        usage(&path, "duplicate", Some(1));
    }

    #[test]
    fn manifest_whitespace_can_exceed_the_old_limit() {
        let tmp = Scratch::new("project-manifest-limit").unwrap();
        let path = tmp.0.join("work.zornproj");
        fs::write(tmp.0.join("a.zorn"), b"a").unwrap();
        let mut bytes = br#"{"format":"zorn.project/v1","sources":["a.zorn"]}"#.to_vec();
        bytes.resize(65_536, b' ');
        fs::write(&path, &bytes).unwrap();
        assert_eq!(read(&path).unwrap()[0].1, b"a");
        bytes.push(b' ');
        fs::write(&path, bytes).unwrap();
        assert_eq!(read(&path).unwrap()[0].1, b"a");
    }

    #[test]
    fn source_lists_are_nonempty_and_can_exceed_256_distinct_spellings() {
        let tmp = Scratch::new("project-count").unwrap();
        let path = tmp.0.join("work.zornproj");
        manifest(&path, json!([]));
        usage(&path, "schema", None);
        let mut names = Vec::new();
        for i in 0..=255u8 {
            let name = format!("{i}.zorn");
            fs::write(tmp.0.join(&name), [i]).unwrap();
            names.push(name);
        }
        manifest(&path, &names);
        let members = read(&path).unwrap();
        assert_eq!(members.len(), 256);
        for (i, (_, bytes)) in members.iter().enumerate() { assert_eq!(bytes, &[i as u8]); }
        names.push("extra.zorn".into());
        fs::write(tmp.0.join("extra.zorn"), b"last").unwrap();
        manifest(&path, names);
        let members = read(&path).unwrap();
        assert_eq!(members.len(), 257);
        assert_eq!(members[256].1, b"last");
    }

    #[test]
    fn a_caller_source_budget_bounds_member_bytes_while_local_reads_have_none() {
        let tmp = Scratch::new("project-source-budget").unwrap();
        let path = tmp.0.join("work.zornproj");
        fs::write(tmp.0.join("first.zorn"), [1; 6]).unwrap();
        fs::write(tmp.0.join("second.zorn"), [2; 5]).unwrap();
        manifest(&path, ["first.zorn", "second.zorn"]);
        let path = path.to_str().unwrap();
        let budgeted = |budget| read_project_budgeted(path, |_, _| {}, budget);
        let members = budgeted(11).unwrap().units.pop().unwrap().members;
        assert_eq!((members[0].1.len(), members[1].1.len()), (6, 5));
        let error = budgeted(10).err().unwrap();
        assert_eq!((error.exit, error.code.as_str()), (EXIT_USAGE, "E_USAGE"));
        assert_eq!(error.details, json!({"path": path, "reason": "limit", "limit": "source_bytes", "index": 1}));
        assert_eq!(read_project_recorded(path, |_, _| {}).unwrap().units[0].members.len(), 2);
    }

    #[test]
    fn actual_bytes_share_one_inclusive_budget() {
        let tmp = Scratch::new("project-bytes").unwrap();
        let path = tmp.0.join("work.zornproj");
        let tail = tmp.0.join("tail.zorn");
        File::create(tmp.0.join("large.zorn")).unwrap().set_len(8 * 1024 * 1024 - 1).unwrap();
        fs::write(tmp.0.join("last.zorn"), [7]).unwrap();
        fs::write(&tail, []).unwrap();
        manifest(&path, ["large.zorn", "last.zorn", "tail.zorn"]);
        let limit = fs::metadata(&path).unwrap().len() + 8 * 1024 * 1024;
        let read = || read_with_budget(path.to_str().unwrap(), &mut InputBudget { limit: Some(limit), observed: 0 }, |_, _| Ok(()));
        let members = read().unwrap().units.pop().unwrap().members;
        assert_eq!(members[0].1.len(), 8 * 1024 * 1024 - 1);
        assert_eq!(members[1].1, [7]);
        assert!(members[2].1.is_empty());
        fs::write(tail, [8]).unwrap();
        let error = read().err().unwrap();
        assert_eq!((error.exit, error.code.as_str()), (EXIT_TARGET, "E_INPUT_RESOURCE"));
        assert_eq!(error.details, json!({"path": tmp.0.join("tail.zorn"), "reason":"quota", "kind":"input_bytes",
            "limit": limit, "observed": limit + 1, "index": 2}));
    }

    #[test]
    fn leaf_and_directory_links_are_rejected_without_reading_their_targets() {
        let tmp = Scratch::new("project-links").unwrap();
        let root = tmp.0.join("project");
        fs::create_dir_all(root.join("nested")).unwrap();
        let outside = tmp.0.join("outside");
        fs::create_dir(&outside).unwrap();
        let target = outside.join("a.zorn");
        fs::write(&target, b"readable source").unwrap();
        let descriptor = outside.join("real.zornproj");
        manifest(&descriptor, ["a.zorn"]);
        for p in [&target, &descriptor] {
            File::open(p).unwrap().set_times(FileTimes::new().set_accessed(UNIX_EPOCH)).unwrap();
        }
        let linked = root.join("link.zornproj");
        symlink(&descriptor, &linked).unwrap();
        assert_io(read(&linked).unwrap_err(), &linked);
        let path = root.join("work.zornproj");
        symlink(&target, root.join("leaf.zorn")).unwrap();
        symlink(&outside, root.join("nested/link")).unwrap();
        for member in ["leaf.zorn", "nested/link/a.zorn"] {
            manifest(&path, [member]);
            assert_io(read(&path).unwrap_err(), &root.join(member));
        }
        for p in [&target, &descriptor] { assert_eq!(fs::metadata(p).unwrap().accessed().unwrap(), UNIX_EPOCH); }
    }

    #[test]
    fn missing_files_and_non_regular_leaves_report_the_selected_path() {
        let tmp = Scratch::new("project-io").unwrap();
        let path = tmp.0.join("work.zornproj");
        assert_io(read(&path).unwrap_err(), &path);
        assert_io(read(&tmp.0).unwrap_err(), &tmp.0);
        fs::create_dir(tmp.0.join("dir.zorn")).unwrap();
        for name in ["missing.zorn", "dir.zorn"] {
            manifest(&path, [name]);
            assert_io(read(&path).unwrap_err(), &tmp.0.join(name));
        }
    }

    #[test]
    fn a_fifo_with_no_writer_cannot_block_either_read() {
        let tmp = Scratch::new("project-fifo").unwrap();
        let path = tmp.0.join("work.zornproj");
        let fifo = tmp.0.join("pipe.zorn");
        let fifo_name = CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: the C string lives through mkfifo and the directory is private to this test.
        assert_eq!(unsafe { libc::mkfifo(fifo_name.as_ptr(), 0o600) }, 0);
        let fifo_manifest = tmp.0.join("pipe.zornproj");
        fs::hard_link(&fifo, &fifo_manifest).unwrap();
        manifest(&path, ["pipe.zorn"]);
        let (tx, rx) = mpsc::channel();
        let inputs = [fifo_manifest.clone(), path];
        std::thread::spawn(move || {
            for path in inputs { tx.send(read(&path).unwrap_err()).unwrap(); }
        });
        for expected in [fifo_manifest, fifo] {
            assert_io(rx.recv_timeout(Duration::from_secs(5)).expect("FIFO read blocked"), &expected);
        }
    }

    fn v2(path: &Path, value: serde_json::Value) {
        let mut value = value;
        value["format"] = FORMAT_V2.into();
        fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
    }

    fn units(path: &Path) -> Result<Vec<ProjectUnit>, Failure> {
        read_project_recorded(path.to_str().unwrap(), |_, _| {}).map(|project| project.units)
    }

    #[test]
    fn libraries_are_read_transitively_once_per_manifest_file() {
        let tmp = Scratch::new("project-libraries").unwrap();
        for dir in ["app", "text", "nums"] { fs::create_dir(tmp.0.join(dir)).unwrap(); }
        v2(&tmp.0.join("app/app.zornproj"), json!({"sources": ["main.zorn"], "libraries": ["../nums/nums.zornproj", "../text/text.zornproj"]}));
        v2(&tmp.0.join("nums/nums.zornproj"), json!({"name": "nums", "sources": ["n.zorn"], "libraries": ["../text/text.zornproj"]}));
        v2(&tmp.0.join("text/text.zornproj"), json!({"name": "text", "sources": ["t.zorn"]}));
        for (file, text) in [("app/main.zorn", "a"), ("nums/n.zorn", "n"), ("text/t.zorn", "t")] { fs::write(tmp.0.join(file), text).unwrap(); }
        let mut recorded = Vec::new();
        let path = tmp.0.join("app/app.zornproj");
        let units = read_project_recorded(path.to_str().unwrap(), |label, _| recorded.push(label.to_owned())).unwrap().units;
        assert_eq!(units.len(), 3, "text is listed twice but read once");
        assert_eq!(units[0].name, None);
        let names: Vec<_> = units[0].libraries.iter().map(|&i| units[i].name.clone().unwrap()).collect();
        assert_eq!(names, ["nums", "text"]);
        let nums = units[0].libraries[0];
        assert_eq!(units[nums].libraries, [units[0].libraries[1]]);
        let text = &units[units[0].libraries[1]];
        let app = tmp.0.join("app");
        assert_eq!(text.members, [(format!("{}/../text/t.zorn", app.display()), b"t".to_vec())]);
        // Every manifest and member is a recorded input exactly once.
        assert_eq!(recorded.len(), 6, "{recorded:?}");
    }

    #[test]
    fn library_names_paths_and_roles_are_validated() {
        let tmp = Scratch::new("project-library-errors").unwrap();
        fs::create_dir(tmp.0.join("lib")).unwrap();
        fs::create_dir(tmp.0.join("other")).unwrap();
        fs::write(tmp.0.join("a.zorn"), "a").unwrap();
        fs::write(tmp.0.join("lib/l.zorn"), "l").unwrap();
        fs::write(tmp.0.join("other/o.zorn"), "o").unwrap();
        let path = tmp.0.join("app.zornproj");
        for bad in ["/abs.zornproj", "./x.zornproj", "x.zorn", "a//b.zornproj", "../.zornproj", "a/./b.zornproj", "..", "a\\b.zornproj", "lib/"] {
            v2(&path, json!({"sources": ["a.zorn"], "libraries": ["lib/lib.zornproj", bad]}));
            usage(&path, "path", Some(1));
        }
        v2(&path, json!({"sources": ["a.zorn"], "libraries": ["lib/lib.zornproj", "lib/lib.zornproj"]}));
        usage(&path, "duplicate", Some(1));

        // A library is not a program, and a listed manifest must name a library.
        let lib = tmp.0.join("lib/lib.zornproj");
        v2(&lib, json!({"name": "text", "sources": ["l.zorn"]}));
        let e = units(&lib).map(|_| ()).unwrap_err();
        assert_eq!((e.code.as_str(), e.details["reason"].as_str()), ("E_USAGE", Some("library")));
        v2(&tmp.0.join("other/other.zornproj"), json!({"sources": ["o.zorn"]}));
        v2(&path, json!({"sources": ["a.zorn"], "libraries": ["lib/lib.zornproj", "other/other.zornproj"]}));
        usage(&path, "library", Some(1));

        // Two manifests with the same name conflict; one manifest listed twice under two spellings repeats it.
        v2(&tmp.0.join("other/other.zornproj"), json!({"name": "text", "sources": ["o.zorn"]}));
        let e = units(&path).map(|_| ()).unwrap_err();
        assert_eq!((e.code.as_str(), e.details["reason"].as_str(), e.details["name"].as_str()), ("E_USAGE", Some("conflict"), Some("text")));
        v2(&path, json!({"sources": ["a.zorn"], "libraries": ["lib/lib.zornproj", "other/../lib/lib.zornproj"]}));
        usage(&path, "duplicate", Some(1));

        // A link anywhere on a library path is refused like a member link.
        symlink(tmp.0.join("lib"), tmp.0.join("linked")).unwrap();
        v2(&path, json!({"sources": ["a.zorn"], "libraries": ["linked/lib.zornproj"]}));
        assert_io(units(&path).map(|_| ()).unwrap_err(), &tmp.0.join("linked/lib.zornproj"));
    }

    fn v3(path: &Path, value: serde_json::Value) {
        let mut value = value;
        value["format"] = FORMAT_V3.into();
        fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
    }

    #[test]
    fn requirements_hold_for_compatible_versions_only() {
        let tmp = Scratch::new("project-versions").unwrap();
        for dir in ["lib", "mid"] { fs::create_dir(tmp.0.join(dir)).unwrap(); }
        for (file, text) in [("a.zorn", "a"), ("lib/l.zorn", "l"), ("mid/m.zorn", "m")] { fs::write(tmp.0.join(file), text).unwrap(); }
        let lib = tmp.0.join("lib/lib.zornproj");
        let path = tmp.0.join("app.zornproj");
        // The keys are new in v3.
        for format in [FORMAT, FORMAT_V2] {
            for extra in [json!({"version": "1.0.0"}), json!({"requires": []})] {
                let mut value = json!({"format": format, "sources": ["a.zorn"]});
                value.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
                fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
                usage(&path, "schema", None);
            }
        }
        for bad in ["1", "1.2", "1.2.3.4", "1.2.x", "01.2.3", "1.2.3-rc", "", "1.2.1234567890", "-1.2.3"] {
            v3(&lib, json!({"name": "text", "sources": ["l.zorn"], "version": bad}));
            usage(&lib, "schema", None);
            v3(&path, json!({"sources": ["a.zorn"], "requires": [{"name": "text", "version": bad}]}));
            usage(&path, "schema", Some(0));
        }
        v3(&path, json!({"sources": ["a.zorn"], "requires": [{"name": "text", "version": "1.0.0", "extra": 1}]}));
        usage(&path, "schema", Some(0));
        v3(&path, json!({"sources": ["a.zorn"], "requires": [{"name": "text", "version": "1.0.0"}, {"name": "text", "version": "2.0.0"}]}));
        usage(&path, "duplicate", Some(1));

        let required = |version: &str| json!({"sources": ["a.zorn"], "libraries": ["lib/lib.zornproj"],
            "requires": [{"name": "text", "version": version}]});
        let refused = |version: &str, reason: &str, found: Option<&str>| {
            v3(&path, required(version));
            let e = units(&path).map(|_| ()).unwrap_err();
            assert_eq!((e.code.as_str(), e.exit, e.details["reason"].as_str()), ("E_LIBRARY_VERSION", EXIT_USAGE, Some(reason)), "{e:?}");
            assert_eq!((e.details["required"].as_str(), e.details["found"].as_str()), (Some(version), found));
            assert_eq!(e.details["path"], json!(path));
        };
        v3(&lib, json!({"name": "text", "sources": ["l.zorn"], "version": "1.2.0"}));
        for ok in ["1.2.0", "1.1.9", "1.0.0"] {
            v3(&path, required(ok));
            units(&path).unwrap();
        }
        refused("1.2.1", "incompatible", Some("1.2.0"));
        refused("2.0.0", "incompatible", Some("1.2.0"));
        refused("0.9.0", "incompatible", Some("1.2.0"));
        // Major 0 has no compatible upgrade: the minor must match too.
        v3(&lib, json!({"name": "text", "sources": ["l.zorn"], "version": "0.2.1"}));
        v3(&path, required("0.2.0"));
        units(&path).unwrap();
        refused("0.1.0", "incompatible", Some("0.2.1"));
        refused("0.2.2", "incompatible", Some("0.2.1"));
        // An unversioned library and a name no library has.
        v3(&lib, json!({"name": "text", "sources": ["l.zorn"]}));
        refused("1.0.0", "unversioned", None);
        v3(&lib, json!({"name": "text", "sources": ["l.zorn"], "version": "1.2.0"}));
        v3(&path, json!({"sources": ["a.zorn"], "libraries": ["lib/lib.zornproj"], "requires": [{"name": "nums", "version": "1.0.0"}]}));
        let e = units(&path).map(|_| ()).unwrap_err();
        assert_eq!((e.code.as_str(), e.details["reason"].as_str(), e.details["library"].as_str()), ("E_LIBRARY_VERSION", Some("missing"), None));
        // A requirement may name a library the program reaches through another library.
        v3(&tmp.0.join("mid/mid.zornproj"), json!({"name": "mid", "sources": ["m.zorn"], "libraries": ["../lib/lib.zornproj"]}));
        v3(&path, json!({"sources": ["a.zorn"], "libraries": ["mid/mid.zornproj"], "requires": [{"name": "text", "version": "1.2.0"}]}));
        let project = read_project_recorded(path.to_str().unwrap(), |_, _| {}).unwrap();
        assert_eq!(project.versions, [None, None, Some("1.2.0".to_owned())]);
    }
}
