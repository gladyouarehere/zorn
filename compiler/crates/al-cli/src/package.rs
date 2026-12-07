//! A distributable application: the built bundle plus every input it was built from (DESIGN.md §10.6.9).

use std::collections::HashSet;
use std::fmt::Display;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use al_syntax::ProjectUnit;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::output::{EXIT_TARGET, Failure};
use crate::project_input::{self as input, Project};

const FORMAT_V1: &str = "agentlang.package/v1";
pub const FORMAT: &str = "agentlang.package/v2";
const MAX_MANIFEST_BYTES: usize = 65_536;
const MAX_SOURCE_BYTES: usize = 8 * 1024 * 1024;
const MAX_LIBRARIES: usize = 64;

/// The `package.json` of a package directory.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub format: String,
    pub ir_hash: String,
    pub bundle_hash: String,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub binary_hash: Option<String>,
    pub run_once: bool,
    units: Vec<Unit>,
}

impl Package {
    pub fn verify_hashes(&self, dir: &Path, ir_hash: &str, bundle_hash: &str) -> Result<(), Failure> {
        for (field, expected, actual) in [("ir_hash", self.ir_hash.as_str(), ir_hash), ("bundle_hash", self.bundle_hash.as_str(), bundle_hash)] {
            if expected != actual {
                let path = dir.join("package.json");
                return Err(Failure::new(EXIT_TARGET, "E_PACKAGE", format!("invalid package {}: {field} does not match", path.display()),
                    json!({"path": path, "reason": "hash", "field": field, "expected": expected, "actual": actual})));
            }
        }
        Ok(())
    }

    pub fn verify_run_once(&self, dir: &Path, actual: bool) -> Result<(), Failure> {
        if self.run_once != actual {
            return Err(invalid(&dir.join("package.json"), "schema", "run_once does not match the recorded program"));
        }
        Ok(())
    }

    pub fn stage_binary(&self, dir: &Path, source: &Path, destination: &Path, expected: &str) -> Result<(), Failure> {
        if source != dir.join(format!("cell-{}.so", &self.bundle_hash[..16])) {
            return Err(invalid(&dir.join("manifest.json"), "schema", "binary must use the bundle_hash file name"));
        }
        let mut input = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(source).map_err(|e| invalid(source, "hash", e))?;
        if !input.metadata().map_err(|e| invalid(source, "hash", e))?.is_file() {
            return Err(invalid(source, "hash", "binary is not a regular file"));
        }
        let mut output = OpenOptions::new().write(true).create_new(true).open(destination)
            .map_err(|e| Failure::io(destination, "create", &e))?;
        let mut hash = Sha256::new();
        let mut buf = [0; 65536];
        loop {
            let n = match input.read(&mut buf) {
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                result => result.map_err(|e| invalid(source, "hash", e))?,
            };
            if n == 0 { break; }
            output.write_all(&buf[..n]).map_err(|e| Failure::io(destination, "write", &e))?;
            hash.update(&buf[..n]);
        }
        let actual = format!("{:x}", hash.finalize());
        if actual != expected {
            let path = dir.join("package.json");
            return Err(Failure::new(EXIT_TARGET, "E_PACKAGE", format!("invalid package {}: binary_hash does not match", path.display()),
                json!({"path": path, "reason": "hash", "field": "binary_hash", "expected": expected, "actual": actual})));
        }
        Ok(())
    }
}

/// One project of the recorded graph: the program (unit 0) or a library.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Unit {
    manifest: String,
    members: Vec<String>,
    libraries: Vec<usize>,
}


fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

fn valid_hash(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn invalid(path: &Path, reason: &str, message: impl Display) -> Failure {
    Failure::new(EXIT_TARGET, "E_PACKAGE", format!("invalid package {}: {message}", path.display()),
        json!({"path": path, "reason": reason}))
}

fn load(root: &File, dir: &Path) -> Result<Option<Package>, Failure> {
    const LIMIT: usize = 2 * 1024 * 1024;
    let path = dir.join("package.json");
    let bytes = match input::read_at(root, "package.json", LIMIT) {
        Ok((bytes, _)) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(invalid(&path, "schema", e)),
    };
    if bytes.len() > LIMIT || bytes.iter().find(|c| !c.is_ascii_whitespace()) != Some(&b'{') {
        return Err(invalid(&path, "schema", "expected a package object of at most 2 MiB"));
    }
    let p: Package = serde_json::from_slice(&bytes).map_err(|e| invalid(&path, "schema", e))?;
    match (p.format.as_str(), p.binary_hash.as_deref()) {
        (FORMAT_V1, None) => {}
        (FORMAT, Some(hash)) if valid_hash(hash) => {}
        (FORMAT, Some(_)) => return Err(invalid(&path, "input", "binary_hash must be a lowercase SHA-256")),
        _ => return Err(invalid(&path, "schema", "invalid package format or binary_hash")),
    }
    Ok(Some(p))
}

pub fn descriptor(dir: &Path) -> Result<Option<Package>, Failure> {
    if !dir.is_dir() { return Ok(None); }
    let root = File::open(dir).map_err(|e| Failure::io(dir, "open package", &e))?;
    load(&root, dir)
}

/// One recorded file's bytes, verified against its hash before it is used.
fn recorded(root: &File, dir: &Path, hash: &str, budget: usize) -> Result<Vec<u8>, Failure> {
    if !valid_hash(hash) {
        return Err(invalid(dir, "input", "expected a lowercase SHA-256"));
    }
    let name = format!("inputs/{hash}");
    let path = dir.join(&name);
    let (bytes, _) = input::read_at(root, &name, budget).map_err(|e| invalid(&path, "hash", e))?;
    if bytes.len() > budget || sha256_hex(&bytes) != hash {
        return Err(invalid(&path, "hash", "input exceeds the project budget or does not match its SHA-256"));
    }
    Ok(bytes)
}

pub fn file_hash(path: &Path) -> Result<String, Failure> {
    let mut file = File::open(path).map_err(|e| invalid(path, "hash", e))?;
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash).map_err(|e| invalid(path, "hash", e))?;
    Ok(format!("{:x}", hash.finalize()))
}

pub fn generated_hash(dir: &Path) -> Result<String, Failure> {
    file_hash(&dir.join("generated.c"))
}

pub fn bundle_manifest(dir: &Path) -> Result<al_ir::Manifest, Failure> {
    let path = dir.join("manifest.json");
    let bytes = std::fs::read(&path).map_err(|e| invalid(&path, "schema", e))?;
    let manifest: al_ir::Manifest = serde_json::from_slice(&bytes).map_err(|e| invalid(&path, "schema", e))?;
    if manifest.target.is_none() || manifest.build.is_none() {
        return Err(invalid(&path, "schema", "bundle target or build profile is missing"));
    }
    Ok(manifest)
}

/// The descriptor and program input, with every recorded file verified before it is used.
pub fn read(dir: &Path) -> Result<(Package, Project), Failure> {
    let descriptor_path = dir.join("package.json");
    let root = File::open(dir).map_err(|e| Failure::io(dir, "open package", &e))?;
    let package = load(&root, dir)?.ok_or_else(|| invalid(&descriptor_path, "schema", "no package.json"))?;
    let count = package.units.len();
    if !(1..=MAX_LIBRARIES + 1).contains(&count) {
        return Err(invalid(&descriptor_path, "graph", "expected one program and at most 64 libraries"));
    }
    let mut remaining = MAX_SOURCE_BYTES;
    let mut project = Project { units: Vec::with_capacity(count), manifests: Vec::with_capacity(count),
        versions: Vec::with_capacity(count), requires: Vec::with_capacity(count) };
    for (index, unit) in package.units.iter().enumerate() {
        let label = format!("unit-{index}/manifest.alproj");
        let bytes = recorded(&root, dir, &unit.manifest, MAX_MANIFEST_BYTES)?;
        let manifest = input::descriptor(&label, &bytes).map_err(|e| invalid(&descriptor_path, "schema", e.message))?;
        let mut edges = HashSet::new();
        if manifest.name.is_some() == (index == 0) || manifest.sources.len() != unit.members.len()
            || manifest.libraries.len() != unit.libraries.len()
            || unit.libraries.iter().any(|&i| i == 0 || i >= count || !edges.insert(i))
            || project.units.iter().any(|u| u.name == manifest.name) {
            return Err(invalid(&descriptor_path, "graph", format_args!("inconsistent manifest or library edges for unit {index}")));
        }
        let mut members = Vec::with_capacity(unit.members.len());
        for (name, hash) in manifest.sources.into_iter().zip(&unit.members) {
            let source = recorded(&root, dir, hash, remaining)?;
            remaining -= source.len();
            members.push((format!("unit-{index}/{name}"), source));
        }
        project.manifests.push((label, bytes));
        project.versions.push(manifest.version);
        project.requires.push(manifest.requires);
        project.units.push(ProjectUnit { name: manifest.name, members, libraries: unit.libraries.clone(), commands: manifest.commands,
            element_type: manifest.element_type });
    }
    crate::project_input::check_versions(&project)?;
    Ok((package, project))
}

/// Store the bytes from the validated reads, never reopen a checkout path.
pub fn record(project: &Project, inputs: &Path, ir_hash: String, bundle_hash: String, binary_hash: String, run_once: bool) -> Result<Package, Failure> {
    let store = |bytes: &[u8]| -> Result<String, Failure> {
        let hash = sha256_hex(bytes);
        let path = inputs.join(&hash);
        if !path.exists() { std::fs::write(&path, bytes).map_err(|e| Failure::io(path, "write", &e))?; }
        Ok(hash)
    };
    let units = project.units.iter().zip(&project.manifests).map(|(unit, (_, bytes))| Ok(Unit {
        manifest: store(bytes)?,
        members: unit.members.iter().map(|(_, b)| store(b)).collect::<Result<_, Failure>>()?,
        libraries: unit.libraries.clone(),
    })).collect::<Result<_, Failure>>()?;
    Ok(Package { format: FORMAT.into(), ir_hash, bundle_hash, binary_hash: Some(binary_hash), run_once, units })
}
