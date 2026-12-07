//! Local `.alproj` input (DESIGN.md §10.1). Only the descriptor is UTF-8 here;
//! member bytes belong to the lexer.

use std::collections::HashSet;

use std::os::unix::fs::MetadataExt;
use std::ffi::CString;
use std::fmt::Display;
use std::fs::{File, Metadata};
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::OpenOptionsExt;

use al_syntax::{ProjectUnit, TypeKind, parse_type};
use serde::Deserialize;
use serde_json::{json, value::RawValue};

use crate::output::{EXIT_USAGE, Failure};

const FORMAT: &str = "agentlang.project/v1";
/// A project that may name itself as a library and list the libraries it imports (DESIGN.md §10.6.6).
const FORMAT_V2: &str = "agentlang.project/v2";
/// A project that may declare a version and the library versions it requires (DESIGN.md §10.6.9).
const FORMAT_V3: &str = "agentlang.project/v3";
pub(crate) const MAX_MANIFEST_BYTES: usize = 65_536;
const MAX_SOURCES: usize = 256;
pub(crate) const MAX_SOURCE_BYTES: usize = 8 * 1024 * 1024;
/// Entries of one `libraries` list, and distinct library projects in one program input.
pub(crate) const MAX_LIBRARIES: usize = 64;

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
}

/// One program input: unit 0 is the program, every other unit a library (DESIGN.md §10.6.6).
pub struct Project {
    pub units: Vec<ProjectUnit>,
    /// Each unit's manifest: its label and bytes.
    pub manifests: Vec<(String, Vec<u8>)>,
    pub versions: Vec<Option<String>>,
    pub requires: Vec<Vec<Requirement>>,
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
    raws.into_iter().enumerate().map(|(index, raw)| serde_json::from_str(raw.get()).map_err(|_| {
        invalid(path, "schema", format_args!("{key}[{index}] must be a string")).with_detail("index", index.into())
    })).collect()
}

fn duplicates(path: &str, key: &str, names: &[String]) -> Result<(), Failure> {
    let mut seen = HashSet::with_capacity(names.len());
    for (index, name) in names.iter().enumerate() {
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
            TypeKind::String if name == al_ir::STRING => {}
            TypeKind::Named(n) if n.name == name && n.hash.is_none() && name != "Element" => {}
            _ => return Err(invalid_type()),
        }
        Some(ty)
    } else { None };
    let count = manifest.sources.len();
    if !(1..=MAX_SOURCES).contains(&count) {
        let error = limit(path, "source_count", format_args!("expected 1–{MAX_SOURCES} sources"));
        return Err(if count == 0 { error } else { error.with_detail("index", MAX_SOURCES.into()) });
    }
    let sources = strings(path, "sources", manifest.sources)?;
    for (index, name) in sources.iter().enumerate() {
        if !name.strip_suffix(".al").is_some_and(|stem| stem.split('/').all(spelled)) {
            return Err(invalid(path, "path", format_args!("invalid .al path at sources[{index}]"))
                .with_detail("index", index.into()));
        }
    }
    duplicates(path, "sources", &sources)?;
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
    if libraries.len() > MAX_LIBRARIES {
        return Err(limit(path, "library_count", format_args!("expected at most {MAX_LIBRARIES} libraries"))
            .with_detail("index", MAX_LIBRARIES.into()));
    }
    // A listed library is a relative manifest path that may leave the project through `..`.
    for (index, library) in libraries.iter().enumerate() {
        let valid = library.strip_suffix(".alproj").is_some_and(|stem| {
            let mut parts: Vec<&str> = stem.split('/').collect();
            let leaf = parts.pop().unwrap_or_default();
            spelled(leaf) && parts.iter().all(|part| *part == ".." || spelled(part))
        });
        if !valid {
            return Err(invalid(path, "path", format_args!("invalid .alproj path at libraries[{index}]"))
                .with_detail("index", index.into()));
        }
    }
    duplicates(path, "libraries", &libraries)?;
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
    for (index, raw) in manifest.requires.unwrap_or_default().into_iter().enumerate() {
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
    if requires.len() > MAX_LIBRARIES {
        return Err(limit(path, "library_count", format_args!("expected at most {MAX_LIBRARIES} requirements"))
            .with_detail("index", MAX_LIBRARIES.into()));
    }
    let names: Vec<String> = requires.iter().map(|r| r.name.clone()).collect();
    duplicates(path, "requires", &names)?;
    Ok(Descriptor { sources, name, libraries, version, requires, commands: manifest.commands.unwrap_or(false), element_type })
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
pub(crate) fn read_at(root: &File, mut name: &str, budget: usize) -> io::Result<(Vec<u8>, Metadata)> {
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
    // O_PATH does not open a device or FIFO for I/O. Reopen only the pinned regular file.
    let file = File::open(format!("/proc/self/fd/{}", entry.as_raw_fd()))?;
    let mut bytes = Vec::new();
    file.take(budget as u64 + 1).read_to_end(&mut bytes)?;
    Ok((bytes, metadata))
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
    read_project_budgeted(path, record, MAX_SOURCE_BYTES)
}

pub fn read_project_budgeted(
    path: &str, mut record: impl FnMut(&str, Metadata), source_budget: usize,
) -> Result<Project, Failure> {
    let (parent, leaf) = split(path);
    let root = File::options().read(true).custom_flags(libc::O_PATH | libc::O_DIRECTORY)
        .open(if parent.is_empty() { "." } else { parent }).map_err(|e| Failure::io(path, "read", &e))?;
    let mut reader = Reader { units: Vec::new(), manifests: Vec::new(), versions: Vec::new(),
        requires: Vec::new(), files: Vec::new(), remaining: source_budget, source_budget, record: &mut record };
    let (descriptor, _) = reader.unit(&root, parent, leaf, path)?;
    if descriptor.name.is_some() {
        return Err(invalid(path, "library", "a library is not a complete program; import it from a program project"));
    }
    // Breadth-first over listed libraries: (unit, directory, directory spelling, listed paths).
    let mut pending = vec![(0usize, root, parent.to_owned(), path.to_owned(), descriptor.libraries)];
    while let Some((unit, dir, dir_label, manifest, libraries)) = pending.pop() {
        let mut names: Vec<(String, usize)> = Vec::new();
        for (index, library) in libraries.iter().enumerate() {
            let (lib_parent, lib_leaf) = split(library);
            let label = format!("{dir_label}{library}");
            let io = |e| Failure::io(label.as_str(), "read", &e);
            let lib_dir = if lib_parent.is_empty() { dir.try_clone().map_err(io)? }
                else { open_dir(&dir, lib_parent.trim_end_matches('/')).map_err(io)? };
            let lib_label = format!("{dir_label}{lib_parent}");
            let known = reader.identify(&lib_dir, lib_leaf).map_err(io)?;
            let lib = match known {
                Some(existing) => existing,
                None => {
                    if reader.units.len() > MAX_LIBRARIES {
                        return Err(limit(&manifest, "library_count",
                            format_args!("expected at most {MAX_LIBRARIES} library projects")).with_detail("index", index.into()));
                    }
                    let (descriptor, lib) = reader.unit(&lib_dir, &lib_label, lib_leaf, &label)?;
                    let Some(name) = descriptor.name.clone() else {
                        return Err(invalid(&manifest, "library", format_args!("libraries[{index}] {label} names no library"))
                            .with_detail("index", index.into()));
                    };
                    if let Some(other) = reader.units.iter().position(|u| u.name.as_deref() == Some(&name)) {
                        return Err(invalid(&label, "conflict",
                            format_args!("another library manifest is also named {name}"))
                            .with_detail("name", name.into()).with_detail("other", reader.manifests[other].0.clone().into()));
                    }
                    reader.units[lib].name = Some(name);
                    pending.push((lib, lib_dir, lib_label, label.clone(), descriptor.libraries));
                    lib
                }
            };
            let Some(name) = reader.units[lib].name.clone() else {
                return Err(invalid(&manifest, "library", "a listed manifest is the root program").with_detail("index", index.into()));
            };
            if names.iter().any(|(n, _)| *n == name) {
                return Err(invalid(&manifest, "duplicate", format_args!("libraries[{index}] repeats library {name}"))
                    .with_detail("index", index.into()));
            }
            names.push((name, lib));
            reader.units[unit].libraries.push(lib);
        }
    }
    let project = Project { units: reader.units, manifests: reader.manifests, versions: reader.versions, requires: reader.requires };
    check_versions(&project)?;
    Ok(project)
}

struct Reader<'r, R> {
    units: Vec<ProjectUnit>,
    manifests: Vec<(String, Vec<u8>)>,
    versions: Vec<Option<String>>,
    requires: Vec<Vec<Requirement>>,
    files: Vec<(u64, u64)>,
    remaining: usize,
    source_budget: usize,
    record: &'r mut R,
}

impl<R: FnMut(&str, Metadata)> Reader<'_, R> {
    /// The unit already read from the manifest `leaf` in `dir`, if any.
    fn identify(&self, dir: &File, leaf: &str) -> io::Result<Option<usize>> {
        let entry = open_at(dir, leaf, 0)?;
        let metadata = entry.metadata()?;
        Ok(self.files.iter().position(|&id| id == (metadata.dev(), metadata.ino())))
    }

    /// Read one manifest and its members into a new unit.
    fn unit(&mut self, dir: &File, parent: &str, leaf: &str, path: &str) -> Result<(Descriptor, usize), Failure> {
        let manifest_io = |e| Failure::io(path, "read", &e);
        let (bytes, metadata) = read_at(dir, leaf, MAX_MANIFEST_BYTES).map_err(manifest_io)?;
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(limit(path, "manifest_bytes", format_args!("manifest exceeds {MAX_MANIFEST_BYTES} bytes")));
        }
        let mut descriptor = descriptor(path, &bytes)?;
        let id = (metadata.dev(), metadata.ino());
        (self.record)(path, metadata);
        let mut members = Vec::with_capacity(descriptor.sources.len());
        for (index, name) in descriptor.sources.iter().enumerate() {
            let result = read_at(dir, name, self.remaining);
            let label = format!("{parent}{name}");
            let (bytes, metadata) = result.map_err(|e| Failure::io(label.as_str(), "read", &e))?;
            if bytes.len() > self.remaining {
                return Err(limit(path, "source_bytes", format_args!("sources exceed {} bytes at index {index}", self.source_budget))
                    .with_detail("index", index.into()));
            }
            self.remaining -= bytes.len();
            (self.record)(&label, metadata);
            members.push((label, bytes));
        }
        self.units.push(ProjectUnit { name: None, members, libraries: Vec::new(), commands: descriptor.commands,
            element_type: descriptor.element_type.take() });
        self.manifests.push((path.to_owned(), bytes));
        self.versions.push(descriptor.version.take());
        self.requires.push(std::mem::take(&mut descriptor.requires));
        self.files.push(id);
        Ok((descriptor, self.units.len() - 1))
    }
}

/// Every requirement names a library of this program input whose declared version satisfies it.
pub(crate) fn check_versions(project: &Project) -> Result<(), Failure> {
    for (index, requirements) in project.requires.iter().enumerate() {
        for requirement in requirements {
            let library = project.units.iter().enumerate().skip(1)
                .find(|(_, unit)| unit.name.as_deref() == Some(requirement.name.as_str()));
            let declared = library.map(|(i, _)| project.versions[i].as_deref());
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
                    "found": found, "reason": reason, "library": library.map(|(i, _)| project.manifests[i].0.clone())})));
        }
    }
    Ok(())
}

/// Open a relative directory path one component at a time, refusing links like a member path.
fn open_dir(root: &File, path: &str) -> io::Result<File> {
    let mut dir = root.try_clone()?;
    for part in path.split('/') { dir = open_at(&dir, part, libc::O_DIRECTORY)?; }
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
    fn ordered_nested_sources_keep_their_bytes_and_selected_parent() {
        let tmp = Scratch::new("project-input").unwrap();
        let root = tmp.0.join("project");
        let selected = tmp.0.join("selected");
        fs::create_dir_all(root.join("Queue-1/_ops")).unwrap();
        symlink(&root, &selected).unwrap(); // The selected manifest's parent may be a link.
        assert_ne!(std::env::current_dir().unwrap(), root);
        let path = selected.join("work.alproj");
        let bad = b"// hi\n\xff";
        fs::write(root.join("Queue-1/_ops/Z_9.al"), bad).unwrap();
        fs::write(root.join("a.al"), b"// no newline").unwrap();
        manifest(&path, ["Queue-1/_ops/Z_9.al", "a.al"]);
        let members = read(&path).unwrap();
        let label = selected.join("Queue-1/_ops/Z_9.al");
        assert_eq!(members[0], (label.to_str().unwrap().to_owned(), bad.to_vec()));
        assert_eq!(members[1], (selected.join("a.al").to_str().unwrap().to_owned(), b"// no newline".to_vec()));
        let (_, diagnostics) = al_syntax::parse_project(members);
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
        let path = root.join("work.alproj");
        manifest(&path, ["nested/a.al"]);
        fs::write(nested.join("a.al"), b"// source").unwrap();
        for dir in [&nested, &root] { fs::set_permissions(dir, fs::Permissions::from_mode(0o100)).unwrap(); }
        let result = read(&path);
        for dir in [&root, &nested] { fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap(); }
        assert_eq!(result.unwrap()[0].1, b"// source");
    }

    #[test]
    fn only_the_two_required_keys_and_supported_format_are_accepted() {
        let tmp = Scratch::new("project-schema").unwrap();
        let path = tmp.0.join("work.alproj");
        for bytes in [
            b"".as_slice(), b"{", b"{}", b"null", b"\xff",
            br#"["agentlang.project/v1",["a.al"]]"#,
            br#"{"format":"agentlang.project/v1"}"#,
            br#"{"sources":["a.al"]}"#,
            br#"{"format":"agentlang.project/v4","sources":["a.al"]}"#,
            br#"{"format":"agentlang.project/v1","sources":["a.al"],"name":"lib"}"#,
            br#"{"format":"agentlang.project/v1","sources":["a.al"],"libraries":[]}"#,
            br#"{"format":"agentlang.project/v2","sources":["a.al"],"name":"1lib"}"#,
            br#"{"format":"agentlang.project/v2","sources":["a.al"],"name":7}"#,
            br#"{"format":"agentlang.project/v2","sources":["a.al"],"libraries":"x.alproj"}"#,
            br#"{"format":1,"sources":["a.al"]}"#,
            br#"{"format":"agentlang.project/v1","sources":"a.al"}"#,
            br#"{"format":"agentlang.project/v1","sources":["a.al"],"extra":0}"#,
            br#"{"format":"agentlang.project/v1","format":"agentlang.project/v1","sources":["a.al"]}"#,
            br#"{"format":"agentlang.project/v1","sources":["a.al"],"\u0073ources":["b.al"]}"#,
            br#"{"format":"agentlang.project/v1","sources":["a.al"]} {}"#,
            b"{\"format\":\"agentlang.project/v1\",\"sources\":[\"\xff.al\"]}",
        ] {
            fs::write(&path, bytes).unwrap();
            usage(&path, "schema", None);
        }
        manifest(&path, json!(["missing.al", 42]));
        usage(&path, "schema", Some(1));
    }

    #[test]
    fn invalid_spellings_and_decoded_duplicates_precede_member_io() {
        let tmp = Scratch::new("project-paths").unwrap();
        let path = tmp.0.join("work.alproj");
        for bad in ["", "/a.al", "./a.al", "p/../a.al", "p//a.al", "p/a.al/", "p\\a.al",
            "p/.al", "a.AL", "a.alproj", "a.al/b.al", "a*.al", "a b.al", "x\0.al", "é.al"] {
            manifest(&path, ["missing.al", bad]);
            usage(&path, "path", Some(1));
        }
        fs::write(&path, br#"{"format":"agentlang.project/v1","sources":["a.al","\u0061.al"]}"#).unwrap();
        usage(&path, "duplicate", Some(1));
    }

    #[test]
    fn manifest_byte_limit_is_inclusive() {
        let tmp = Scratch::new("project-manifest-limit").unwrap();
        let path = tmp.0.join("work.alproj");
        fs::write(tmp.0.join("a.al"), b"a").unwrap();
        let mut bytes = br#"{"format":"agentlang.project/v1","sources":["a.al"]}"#.to_vec();
        bytes.resize(65_536, b' ');
        fs::write(&path, &bytes).unwrap();
        assert_eq!(read(&path).unwrap()[0].1, b"a");
        bytes.push(b' ');
        fs::write(&path, bytes).unwrap();
        assert_eq!(usage(&path, "limit", None).details["limit"], "manifest_bytes");
    }

    #[test]
    fn source_count_is_one_through_256_distinct_spellings() {
        let tmp = Scratch::new("project-count").unwrap();
        let path = tmp.0.join("work.alproj");
        manifest(&path, json!([]));
        assert_eq!(usage(&path, "limit", None).details["limit"], "source_count");
        let mut names = Vec::new();
        for i in 0..=255u8 {
            let name = format!("{i}.al");
            fs::write(tmp.0.join(&name), [i]).unwrap();
            names.push(name);
        }
        manifest(&path, &names);
        let members = read(&path).unwrap();
        assert_eq!(members.len(), 256);
        for (i, (_, bytes)) in members.iter().enumerate() { assert_eq!(bytes, &[i as u8]); }
        names.push("extra.al".into());
        manifest(&path, names);
        assert_eq!(usage(&path, "limit", Some(256)).details["limit"], "source_count");
    }

    #[test]
    fn actual_source_bytes_share_one_inclusive_budget() {
        let tmp = Scratch::new("project-bytes").unwrap();
        let path = tmp.0.join("work.alproj");
        let tail = tmp.0.join("tail.al");
        File::create(tmp.0.join("large.al")).unwrap().set_len(8 * 1024 * 1024 - 1).unwrap();
        fs::write(tmp.0.join("last.al"), [7]).unwrap();
        fs::write(&tail, []).unwrap();
        manifest(&path, ["large.al", "last.al", "tail.al"]);
        let members = read(&path).unwrap();
        assert_eq!(members[0].1.len(), 8 * 1024 * 1024 - 1);
        assert_eq!(members[1].1, [7]);
        assert!(members[2].1.is_empty());
        fs::write(tail, [8]).unwrap();
        assert_eq!(usage(&path, "limit", Some(2)).details["limit"], "source_bytes");
    }

    #[test]
    fn leaf_and_directory_links_are_rejected_without_reading_their_targets() {
        let tmp = Scratch::new("project-links").unwrap();
        let root = tmp.0.join("project");
        fs::create_dir_all(root.join("nested")).unwrap();
        let outside = tmp.0.join("outside");
        fs::create_dir(&outside).unwrap();
        let target = outside.join("a.al");
        fs::write(&target, b"readable source").unwrap();
        let descriptor = outside.join("real.alproj");
        manifest(&descriptor, ["a.al"]);
        for p in [&target, &descriptor] {
            File::open(p).unwrap().set_times(FileTimes::new().set_accessed(UNIX_EPOCH)).unwrap();
        }
        let linked = root.join("link.alproj");
        symlink(&descriptor, &linked).unwrap();
        assert_io(read(&linked).unwrap_err(), &linked);
        let path = root.join("work.alproj");
        symlink(&target, root.join("leaf.al")).unwrap();
        symlink(&outside, root.join("nested/link")).unwrap();
        for member in ["leaf.al", "nested/link/a.al"] {
            manifest(&path, [member]);
            assert_io(read(&path).unwrap_err(), &root.join(member));
        }
        for p in [&target, &descriptor] { assert_eq!(fs::metadata(p).unwrap().accessed().unwrap(), UNIX_EPOCH); }
    }

    #[test]
    fn missing_files_and_non_regular_leaves_report_the_selected_path() {
        let tmp = Scratch::new("project-io").unwrap();
        let path = tmp.0.join("work.alproj");
        assert_io(read(&path).unwrap_err(), &path);
        assert_io(read(&tmp.0).unwrap_err(), &tmp.0);
        fs::create_dir(tmp.0.join("dir.al")).unwrap();
        for name in ["missing.al", "dir.al"] {
            manifest(&path, [name]);
            assert_io(read(&path).unwrap_err(), &tmp.0.join(name));
        }
    }

    #[test]
    fn a_fifo_with_no_writer_cannot_block_either_read() {
        let tmp = Scratch::new("project-fifo").unwrap();
        let path = tmp.0.join("work.alproj");
        let fifo = tmp.0.join("pipe.al");
        let fifo_name = CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: the C string lives through mkfifo and the directory is private to this test.
        assert_eq!(unsafe { libc::mkfifo(fifo_name.as_ptr(), 0o600) }, 0);
        let fifo_manifest = tmp.0.join("pipe.alproj");
        fs::hard_link(&fifo, &fifo_manifest).unwrap();
        manifest(&path, ["pipe.al"]);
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
        v2(&tmp.0.join("app/app.alproj"), json!({"sources": ["main.al"], "libraries": ["../nums/nums.alproj", "../text/text.alproj"]}));
        v2(&tmp.0.join("nums/nums.alproj"), json!({"name": "nums", "sources": ["n.al"], "libraries": ["../text/text.alproj"]}));
        v2(&tmp.0.join("text/text.alproj"), json!({"name": "text", "sources": ["t.al"]}));
        for (file, text) in [("app/main.al", "a"), ("nums/n.al", "n"), ("text/t.al", "t")] { fs::write(tmp.0.join(file), text).unwrap(); }
        let mut recorded = Vec::new();
        let path = tmp.0.join("app/app.alproj");
        let units = read_project_recorded(path.to_str().unwrap(), |label, _| recorded.push(label.to_owned())).unwrap().units;
        assert_eq!(units.len(), 3, "text is listed twice but read once");
        assert_eq!(units[0].name, None);
        let names: Vec<_> = units[0].libraries.iter().map(|&i| units[i].name.clone().unwrap()).collect();
        assert_eq!(names, ["nums", "text"]);
        let nums = units[0].libraries[0];
        assert_eq!(units[nums].libraries, [units[0].libraries[1]]);
        let text = &units[units[0].libraries[1]];
        let app = tmp.0.join("app");
        assert_eq!(text.members, [(format!("{}/../text/t.al", app.display()), b"t".to_vec())]);
        // Every manifest and member is a recorded input exactly once.
        assert_eq!(recorded.len(), 6, "{recorded:?}");
    }

    #[test]
    fn library_names_paths_and_roles_are_validated() {
        let tmp = Scratch::new("project-library-errors").unwrap();
        fs::create_dir(tmp.0.join("lib")).unwrap();
        fs::create_dir(tmp.0.join("other")).unwrap();
        fs::write(tmp.0.join("a.al"), "a").unwrap();
        fs::write(tmp.0.join("lib/l.al"), "l").unwrap();
        fs::write(tmp.0.join("other/o.al"), "o").unwrap();
        let path = tmp.0.join("app.alproj");
        for bad in ["/abs.alproj", "./x.alproj", "x.al", "a//b.alproj", "../.alproj", "a/./b.alproj", "..", "a\\b.alproj", "lib/"] {
            v2(&path, json!({"sources": ["a.al"], "libraries": ["lib/lib.alproj", bad]}));
            usage(&path, "path", Some(1));
        }
        v2(&path, json!({"sources": ["a.al"], "libraries": ["lib/lib.alproj", "lib/lib.alproj"]}));
        usage(&path, "duplicate", Some(1));

        // A library is not a program, and a listed manifest must name a library.
        let lib = tmp.0.join("lib/lib.alproj");
        v2(&lib, json!({"name": "text", "sources": ["l.al"]}));
        let e = units(&lib).map(|_| ()).unwrap_err();
        assert_eq!((e.code.as_str(), e.details["reason"].as_str()), ("E_USAGE", Some("library")));
        v2(&tmp.0.join("other/other.alproj"), json!({"sources": ["o.al"]}));
        v2(&path, json!({"sources": ["a.al"], "libraries": ["lib/lib.alproj", "other/other.alproj"]}));
        usage(&path, "library", Some(1));

        // Two manifests with the same name conflict; one manifest listed twice under two spellings repeats it.
        v2(&tmp.0.join("other/other.alproj"), json!({"name": "text", "sources": ["o.al"]}));
        let e = units(&path).map(|_| ()).unwrap_err();
        assert_eq!((e.code.as_str(), e.details["reason"].as_str(), e.details["name"].as_str()), ("E_USAGE", Some("conflict"), Some("text")));
        v2(&path, json!({"sources": ["a.al"], "libraries": ["lib/lib.alproj", "other/../lib/lib.alproj"]}));
        usage(&path, "duplicate", Some(1));

        // A link anywhere on a library path is refused like a member link.
        symlink(tmp.0.join("lib"), tmp.0.join("linked")).unwrap();
        v2(&path, json!({"sources": ["a.al"], "libraries": ["linked/lib.alproj"]}));
        assert_io(units(&path).map(|_| ()).unwrap_err(), &tmp.0.join("linked/lib.alproj"));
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
        for (file, text) in [("a.al", "a"), ("lib/l.al", "l"), ("mid/m.al", "m")] { fs::write(tmp.0.join(file), text).unwrap(); }
        let lib = tmp.0.join("lib/lib.alproj");
        let path = tmp.0.join("app.alproj");
        // The keys are new in v3.
        for format in [FORMAT, FORMAT_V2] {
            for extra in [json!({"version": "1.0.0"}), json!({"requires": []})] {
                let mut value = json!({"format": format, "sources": ["a.al"]});
                value.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
                fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
                usage(&path, "schema", None);
            }
        }
        for bad in ["1", "1.2", "1.2.3.4", "1.2.x", "01.2.3", "1.2.3-rc", "", "1.2.1234567890", "-1.2.3"] {
            v3(&lib, json!({"name": "text", "sources": ["l.al"], "version": bad}));
            usage(&lib, "schema", None);
            v3(&path, json!({"sources": ["a.al"], "requires": [{"name": "text", "version": bad}]}));
            usage(&path, "schema", Some(0));
        }
        v3(&path, json!({"sources": ["a.al"], "requires": [{"name": "text", "version": "1.0.0", "extra": 1}]}));
        usage(&path, "schema", Some(0));
        v3(&path, json!({"sources": ["a.al"], "requires": [{"name": "text", "version": "1.0.0"}, {"name": "text", "version": "2.0.0"}]}));
        usage(&path, "duplicate", Some(1));

        let required = |version: &str| json!({"sources": ["a.al"], "libraries": ["lib/lib.alproj"],
            "requires": [{"name": "text", "version": version}]});
        let refused = |version: &str, reason: &str, found: Option<&str>| {
            v3(&path, required(version));
            let e = units(&path).map(|_| ()).unwrap_err();
            assert_eq!((e.code.as_str(), e.exit, e.details["reason"].as_str()), ("E_LIBRARY_VERSION", EXIT_USAGE, Some(reason)), "{e:?}");
            assert_eq!((e.details["required"].as_str(), e.details["found"].as_str()), (Some(version), found));
            assert_eq!(e.details["path"], json!(path));
        };
        v3(&lib, json!({"name": "text", "sources": ["l.al"], "version": "1.2.0"}));
        for ok in ["1.2.0", "1.1.9", "1.0.0"] {
            v3(&path, required(ok));
            units(&path).unwrap();
        }
        refused("1.2.1", "incompatible", Some("1.2.0"));
        refused("2.0.0", "incompatible", Some("1.2.0"));
        refused("0.9.0", "incompatible", Some("1.2.0"));
        // Major 0 has no compatible upgrade: the minor must match too.
        v3(&lib, json!({"name": "text", "sources": ["l.al"], "version": "0.2.1"}));
        v3(&path, required("0.2.0"));
        units(&path).unwrap();
        refused("0.1.0", "incompatible", Some("0.2.1"));
        refused("0.2.2", "incompatible", Some("0.2.1"));
        // An unversioned library and a name no library has.
        v3(&lib, json!({"name": "text", "sources": ["l.al"]}));
        refused("1.0.0", "unversioned", None);
        v3(&lib, json!({"name": "text", "sources": ["l.al"], "version": "1.2.0"}));
        v3(&path, json!({"sources": ["a.al"], "libraries": ["lib/lib.alproj"], "requires": [{"name": "nums", "version": "1.0.0"}]}));
        let e = units(&path).map(|_| ()).unwrap_err();
        assert_eq!((e.code.as_str(), e.details["reason"].as_str(), e.details["library"].as_str()), ("E_LIBRARY_VERSION", Some("missing"), None));
        // A requirement may name a library the program reaches through another library.
        v3(&tmp.0.join("mid/mid.alproj"), json!({"name": "mid", "sources": ["m.al"], "libraries": ["../lib/lib.alproj"]}));
        v3(&path, json!({"sources": ["a.al"], "libraries": ["mid/mid.alproj"], "requires": [{"name": "text", "version": "1.2.0"}]}));
        let project = read_project_recorded(path.to_str().unwrap(), |_, _| {}).unwrap();
        assert_eq!(project.versions, [None, None, Some("1.2.0".to_owned())]);
    }
}
