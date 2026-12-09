//! A distributable application: the built bundle plus every input it was built from (DESIGN.md §10.6.9).

use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::fmt::{self, Display};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, BufWriter, ErrorKind, Read, Write};
use std::marker::PhantomData;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use zorn_codegen_c::BundleReport;
use zorn_ir::ProgramIr;
use zorn_syntax::ProjectUnit;
use serde::de::{Error as _, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, value::RawValue};
use sha2::{Digest, Sha256};

use crate::output::{Ctx, EXIT_TARGET, Failure};
use crate::pipeline::{self, Scratch};
use crate::project_input::{self as input, InputBudget, Project};

const FORMAT_V1: &str = "zorn.package/v1";
pub const FORMAT: &str = "zorn.package/v2";
const BUILD_USAGE: &str = "zorn build <package> [-o out.zornbundle]";

pub struct Package {
    pub ir_hash: String,
    pub bundle_hash: String,
    pub binary_hash: Option<String>,
    pub run_once: bool,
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

/// Indexes are written as native integers, but decoded as exact JSON tokens so an
/// unrepresentable integer can be distinguished from a malformed index.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, bound(deserialize = "I: Deserialize<'de>"))]
struct Descriptor<I> {
    format: String,
    ir_hash: String,
    bundle_hash: String,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    binary_hash: Option<String>,
    run_once: bool,
    #[serde(deserialize_with = "read_list")]
    units: Vec<Unit<I>>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, bound(deserialize = "I: Deserialize<'de>"))]
struct Unit<I> {
    manifest: String,
    #[serde(deserialize_with = "read_list")]
    members: Vec<String>,
    #[serde(deserialize_with = "read_list")]
    libraries: Vec<I>,
}

const LIST_ALLOCATION: &str = "cannot allocate package descriptor list";

fn read_list<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Vec<T>, D::Error> {
    struct List<T>(PhantomData<T>);

    impl<'de, T: Deserialize<'de>> Visitor<'de> for List<T> {
        type Value = Vec<T>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a list")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<T>, A::Error> {
            let mut list = Vec::new();
            while let Some(value) = seq.next_element()? {
                list.try_reserve(1).map_err(|_| A::Error::custom(LIST_ALLOCATION))?;
                list.push(value);
            }
            Ok(list)
        }
    }

    d.deserialize_seq(List(PhantomData))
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

fn resource(path: &Path, reason: &str, kind: &str, message: impl Display) -> Failure {
    Failure::new(EXIT_TARGET, "E_INPUT_RESOURCE", format!("cannot process package input {}: {message}", path.display()),
        json!({"path": path, "reason": reason, "kind": kind}))
}

fn input_error(path: &Path, reason: &str, e: Failure) -> Failure {
    if e.code == "E_INPUT_RESOURCE" { e } else { invalid(path, reason, e.message) }
}

fn open_dir(dir: &Path) -> Result<File, Failure> {
    File::options().read(true).custom_flags(libc::O_PATH | libc::O_DIRECTORY)
        .open(dir).map_err(|e| input::input_io(&dir.to_string_lossy(), e))
}

fn load<'a>(path: &Path, bytes: &'a [u8]) -> Result<Descriptor<&'a RawValue>, Failure> {
    if bytes.iter().find(|c| !c.is_ascii_whitespace()) != Some(&b'{') {
        return Err(invalid(path, "schema", "expected a package object"));
    }
    let p: Descriptor<&RawValue> = serde_json::from_slice(bytes).map_err(|e| {
        if e.to_string().starts_with(LIST_ALLOCATION) {
            resource(path, "resource", "memory", e)
        } else {
            invalid(path, "schema", e)
        }
    })?;
    match (p.format.as_str(), p.binary_hash.as_deref()) {
        (FORMAT_V1, None) => {}
        (FORMAT, Some(hash)) if valid_hash(hash) => {}
        (FORMAT, Some(_)) => return Err(invalid(path, "input", "binary_hash must be a lowercase SHA-256")),
        _ => return Err(invalid(path, "schema", "invalid package format or binary_hash")),
    }
    Ok(p)
}

fn pinned(root: &File, name: &str, path: &Path, reason: &str) -> Result<(File, Metadata), Failure> {
    input::pin_regular(root, name).map_err(|e| input_error(path, reason, input::input_io(&path.to_string_lossy(), e)))
}

/// One recorded file's bytes, verified against its hash before it is used.
fn recorded(
    root: &File, dir: &Path, hash: &str, budget: &mut InputBudget,
    record: &mut impl FnMut(&Path, Metadata) -> Result<(), Failure>,
) -> Result<Vec<u8>, Failure> {
    if !valid_hash(hash) {
        return Err(invalid(dir, "input", "expected a lowercase SHA-256"));
    }
    let name = format!("inputs/{hash}");
    let path = dir.join(&name);
    let (entry, metadata) = pinned(root, &name, &path, "hash")?;
    let bytes = budget.read(&entry, &path.to_string_lossy()).map_err(|e| input_error(&path, "hash", e))?;
    if sha256_hex(&bytes) != hash {
        return Err(invalid(&path, "hash", "input does not match its SHA-256"));
    }
    record(&path, metadata)?;
    Ok(bytes)
}

pub fn file_hash(path: &Path) -> Result<String, Failure> {
    let mut file = File::open(path).map_err(|e| invalid(path, "hash", e))?;
    let mut hash = Sha256::new();
    io::copy(&mut file, &mut hash).map_err(|e| invalid(path, "hash", e))?;
    Ok(format!("{:x}", hash.finalize()))
}

pub fn generated_hash(dir: &Path) -> Result<String, Failure> {
    let path = dir.join("generated.c");
    let (file, _) = pinned(&open_dir(dir)?, "generated.c", &path, "hash")?;
    let io = |e| input_error(&path, "hash", input::input_io(&path.to_string_lossy(), e));
    let mut file = input::open_pinned(&file).map_err(io)?;
    let mut hash = Sha256::new();
    io::copy(&mut file, &mut hash).map_err(io)?;
    Ok(format!("{:x}", hash.finalize()))
}

fn bundle_manifest(
    root: &File, dir: &Path, record: &mut impl FnMut(&Path, Metadata) -> Result<(), Failure>,
) -> Result<zorn_ir::Manifest, Failure> {
    let path = dir.join("manifest.json");
    let (file, metadata) = pinned(root, "manifest.json", &path, "schema")?;
    let bytes = InputBudget::default().read(&file, &path.to_string_lossy()).map_err(|e| input_error(&path, "schema", e))?;
    let manifest: zorn_ir::Manifest = serde_json::from_slice(&bytes).map_err(|e| invalid(&path, "schema", e))?;
    if manifest.target.is_none() || manifest.build.is_none() {
        return Err(invalid(&path, "schema", "bundle target or build profile is missing"));
    }
    record(&path, metadata)?;
    Ok(manifest)
}

fn library_index(path: &Path, raw: &RawValue, index: usize) -> Result<usize, Failure> {
    let text = raw.get();
    if !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid(path, "schema", "expected a nonnegative integer library index").with_detail("index", index.into()));
    }
    text.parse().map_err(|_| {
        let mut failure = resource(path, "representation", "package_unit_index", "library index does not fit in usize")
            .with_detail("limit", usize::MAX.into()).with_detail("index", index.into());
        if let Ok(observed) = text.parse::<u64>() {
            failure = failure.with_detail("observed", observed.into());
        }
        failure
    })
}

fn check_graph(path: &Path, project: &Project) -> Result<(), Failure> {
    let count = project.units.len();
    let allocation = |e| input::allocation(&path.to_string_lossy(), e);
    let mut names = HashSet::new();
    let mut reachable = Vec::new();
    let mut pending = Vec::new();
    names.try_reserve(count - 1).map_err(allocation)?;
    reachable.try_reserve_exact(count).map_err(allocation)?;
    pending.try_reserve_exact(count).map_err(allocation)?;
    for (index, unit) in project.units.iter().enumerate().skip(1) {
        if !names.insert(&unit.name) {
            return Err(invalid(path, "graph", format_args!("repeated library name in unit {index}")));
        }
    }
    reachable.resize(count, false);
    reachable[0] = true;
    pending.push(0);
    while let Some(index) = pending.pop() {
        for &lib in &project.units[index].libraries {
            if !reachable[lib] {
                reachable[lib] = true;
                pending.push(lib);
            }
        }
    }
    if let Some(index) = reachable.iter().position(|&seen| !seen) {
        return Err(invalid(path, "graph", format_args!("unreachable library unit {index}")));
    }
    Ok(())
}

pub fn read(dir: &Path) -> Result<Option<(Package, Project)>, Failure> {
    if !dir.is_dir() { return Ok(None); }
    read_at(&open_dir(dir)?, dir, |_, _| Ok(()))
}

/// The descriptor and program inputs are read from one pinned package directory.
fn read_at(
    root: &File, dir: &Path, mut record: impl FnMut(&Path, Metadata) -> Result<(), Failure>,
) -> Result<Option<(Package, Project)>, Failure> {
    let path = dir.join("package.json");
    let (entry, metadata) = match input::pin_regular(root, "package.json") {
        Ok(entry) => entry,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(input_error(&path, "schema", input::input_io(&path.to_string_lossy(), e))),
    };
    let mut budget = InputBudget::from_env()?;
    let bytes = budget.read(&entry, &path.to_string_lossy()).map_err(|e| input_error(&path, "schema", e))?;
    let package = load(&path, &bytes)?;
    record(&path, metadata)?;
    drop(entry);
    let count = package.units.len();
    if count == 0 {
        return Err(invalid(&path, "graph", "expected a root program"));
    }
    let allocation = |e| input::allocation(&path.to_string_lossy(), e);
    let mut project = Project { units: Vec::new(), manifests: Vec::new(), versions: Vec::new(), requires: Vec::new(), native: None };
    project.units.try_reserve_exact(count).map_err(allocation)?;
    project.manifests.try_reserve_exact(count).map_err(allocation)?;
    project.versions.try_reserve_exact(count).map_err(allocation)?;
    project.requires.try_reserve_exact(count).map_err(allocation)?;

    for (index, unit) in package.units.into_iter().enumerate() {
        let label = format!("unit-{index}/manifest.zornproj");
        let bytes = recorded(root, dir, &unit.manifest, &mut budget, &mut record).map_err(|e| input::at_index(e, index))?;
        let manifest_path = dir.join("inputs").join(&unit.manifest);
        let manifest = input::descriptor(&manifest_path.to_string_lossy(), &bytes)
            .map_err(|e| input::at_index(input_error(&manifest_path, "schema", e), index))?;
        if manifest.native.is_some() {
            return Err(invalid(&path, "schema", "native project inputs are not supported in a portable package"));
        }
        if manifest.name.is_some() == (index == 0) || manifest.sources.len() != unit.members.len()
            || manifest.libraries.len() != unit.libraries.len() {
            return Err(invalid(&path, "graph", format_args!("inconsistent manifest or library edges for unit {index}")));
        }
        let mut libraries = Vec::new();
        let mut edges = HashSet::new();
        libraries.try_reserve_exact(unit.libraries.len()).map_err(allocation)?;
        edges.try_reserve(unit.libraries.len()).map_err(allocation)?;
        for (edge, raw) in unit.libraries.into_iter().enumerate() {
            let library = library_index(&path, raw, edge)?;
            if library == 0 || library >= count || !edges.insert(library) {
                return Err(invalid(&path, "graph", format_args!("invalid library edge for unit {index}"))
                    .with_detail("index", edge.into()));
            }
            libraries.push(library);
        }
        let mut members = Vec::new();
        members.try_reserve_exact(unit.members.len()).map_err(allocation)?;
        for (member, (name, hash)) in manifest.sources.into_iter().zip(&unit.members).enumerate() {
            let source = recorded(root, dir, hash, &mut budget, &mut record).map_err(|e| input::at_index(e, member))?;
            members.push((format!("unit-{index}/{name}"), source));
        }
        project.manifests.push((label, bytes));
        project.versions.push(manifest.version);
        project.requires.push(manifest.requires);
        project.units.push(ProjectUnit { name: manifest.name, members, libraries, commands: manifest.commands,
            element_type: manifest.element_type });
    }
    check_graph(&path, &project)?;
    input::check_versions(&project)?;
    Ok(Some((Package { ir_hash: package.ir_hash, bundle_hash: package.bundle_hash, binary_hash: package.binary_hash,
        run_once: package.run_once }, project)))
}

/// Map recoverable write failures before the staging directory is published.
pub fn output_io(path: &Path, action: &str, e: &io::Error) -> Failure {
    match e.raw_os_error() {
        Some(libc::ENOSPC | libc::EDQUOT | libc::EFBIG) => resource(path, "resource", "scratch_space", e),
        Some(libc::EMFILE | libc::ENFILE) => resource(path, "resource", "file_descriptors", e),
        Some(libc::ENOMEM) => resource(path, "resource", "memory", e),
        _ => Failure::io(path, action, e),
    }
}

pub fn stage_build(ir: &ProgramIr, staging: &Path) -> Result<BundleReport, Failure> {
    pipeline::build(ir, staging).map_err(|e| scratch_failure(staging, e))
}

/// Store the bytes from the validated reads, never reopen a checkout path.
pub fn record(
    project: &Project, dir: &Path, ir_hash: String, bundle_hash: String, binary_hash: String, run_once: bool,
) -> Result<Package, Failure> {
    let inputs = dir.join("inputs");
    fs::create_dir(&inputs).map_err(|e| output_io(&inputs, "create", &e))?;
    let store = |bytes: &[u8]| -> Result<String, Failure> {
        let hash = sha256_hex(bytes);
        let path = inputs.join(&hash);
        match File::options().write(true).create_new(true).open(&path) {
            Ok(mut file) => file.write_all(bytes).and_then(|_| file.sync_all()).map_err(|e| output_io(&path, "write", &e))?,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(output_io(&path, "create", &e)),
        }
        Ok(hash)
    };
    let path = dir.join("package.json");
    let allocation = |e| input::allocation(&path.to_string_lossy(), e);
    let mut units = Vec::new();
    units.try_reserve_exact(project.units.len()).map_err(allocation)?;
    for (unit, (_, bytes)) in project.units.iter().zip(&project.manifests) {
        let mut members = Vec::new();
        let mut libraries = Vec::new();
        members.try_reserve_exact(unit.members.len()).map_err(allocation)?;
        libraries.try_reserve_exact(unit.libraries.len()).map_err(allocation)?;
        for (_, bytes) in &unit.members { members.push(store(bytes)?); }
        libraries.extend_from_slice(&unit.libraries);
        units.push(Unit { manifest: store(bytes)?, members, libraries });
    }

    let descriptor = Descriptor { format: FORMAT.into(), ir_hash, bundle_hash, binary_hash: Some(binary_hash), run_once, units };
    let mut file = BufWriter::new(File::create(&path).map_err(|e| output_io(&path, "create", &e))?);
    serde_json::to_writer_pretty(&mut file, &descriptor).map_err(|e| {
        if e.is_io() { output_io(&path, "write", &e.into()) }
        else { Failure::internal(format!("cannot encode package.json: {e}")) }
    })?;
    file.flush().and_then(|_| file.get_ref().sync_all()).map_err(|e| output_io(&path, "write", &e))?;
    Ok(Package { ir_hash: descriptor.ir_hash, bundle_hash: descriptor.bundle_hash, binary_hash: descriptor.binary_hash, run_once })
}

fn resolve_out(dir: &Path, out: &Path) -> Result<(PathBuf, bool), Failure> {
    let source = dir.canonicalize().map_err(|e| Failure::io(dir, "resolve package", &e))?;
    let (resolved, exists) = match out.canonicalize() {
        Ok(resolved) => (resolved, true),
        Err(e) if e.kind() == ErrorKind::NotFound && out.file_name().is_some() => {
            let parent = out.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
            let parent = parent.canonicalize().map_err(|e| Failure::io(parent, "resolve rebuild parent", &e))?;
            (parent.join(out.file_name().unwrap()), false)
        }
        Err(e) => return Err(Failure::io(out, "resolve rebuild destination", &e)),
    };
    if resolved.starts_with(&source) || source.starts_with(&resolved) {
        return Err(Failure::usage(format!("{} overlaps the package; build it elsewhere", out.display()), BUILD_USAGE));
    }
    Ok((resolved, exists))
}

fn preserve_entries(from: &Path, to: &Path) -> Result<(), Failure> {
    for entry in fs::read_dir(from).map_err(|e| output_io(from, "read", &e))? {
        let entry = entry.map_err(|e| output_io(from, "read", &e))?;
        let source = entry.path();
        let target = to.join(entry.file_name());
        let kind = entry.file_type().map_err(|e| output_io(&source, "inspect", &e))?;
        if kind.is_dir() {
            fs::create_dir(&target).map_err(|e| output_io(&target, "stage directory", &e))?;
            preserve_entries(&source, &target)?;
            let mode = entry.metadata().map_err(|e| output_io(&source, "inspect", &e))?.permissions();
            fs::set_permissions(&target, mode).map_err(|e| output_io(&target, "set permissions on", &e))?;
        } else if !target.exists() {
            fs::hard_link(&source, &target).map_err(|e| output_io(&target, "stage existing file", &e))?;
        }
    }
    Ok(())
}

pub fn stage_dir(what: &str, parent: &Path) -> Result<Scratch, Failure> {
    Scratch::in_dir(what, parent).map_err(|e| scratch_failure(parent, e))
}

fn scratch_failure(path: &Path, e: Failure) -> Failure {
    // The native compiler and code generator report scratch I/O failures as text.
    if matches!(e.code.as_str(), "E_IO" | "E_CC_FAILED") {
        let compiler_output = e.details["output"].as_str().unwrap_or("");
        if ["No space left on device", "Disk quota exceeded", "File too large"].iter()
            .any(|reason| e.message.contains(reason) || compiler_output.contains(reason)) {
            return resource(path, "resource", "scratch_space", e.message);
        }
    }
    e
}

pub(crate) fn build_native_project(ir: &ProgramIr, platform: &zorn_check::Platform, native: &crate::native_project::NativeProject,
    out: &Path, recorded: Vec<(PathBuf, Metadata)>) -> Result<BundleReport, Failure> {
    let parent = out.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let parent = parent.canonicalize().map_err(|e| output_io(parent, "resolve build destination", &e))?;
    let name = out.file_name().ok_or_else(|| Failure::usage("use a dedicated bundle directory for native output", BUILD_USAGE))?;
    let output = parent.join(name);
    let exists = output.try_exists().map_err(|e| output_io(&output, "inspect", &e))?;
    if exists && (!output.is_dir() || output.is_symlink() || (!output.join("manifest.json").is_file()
        && fs::read_dir(&output).map_err(|e| output_io(&output, "inspect", &e))?.next().is_some())) {
        return Err(Failure::usage("native output must be a bundle directory or a new or empty directory", BUILD_USAGE));
    }
    let staging = stage_dir("native-build", &parent)?;
    let report = pipeline::build_native(ir, platform, native, &staging.0)?;
    let inputs = recorded.into_iter().map(|(p, m)| ((m.dev(), m.ino()), p)).collect();
    publish_staged(report, &staging, &output, out, exists, &inputs)
}

/// Rebuild from recorded inputs and publish the verified bundle as one directory.
pub fn rebuild(ctx: &mut Ctx, dir: &Path, out: &Path) -> Result<BundleReport, Failure> {
    let (output, exists) = resolve_out(dir, out)?;
    let root = open_dir(dir)?;
    let mut inputs = HashMap::new();
    let mut record = |path: &Path, metadata: Metadata| {
        let key = (metadata.dev(), metadata.ino());
        if !inputs.contains_key(&key) {
            inputs.try_reserve(1).map_err(|e| input::allocation(&path.to_string_lossy(), e))?;
            inputs.insert(key, path.to_path_buf());
        }
        Ok(())
    };
    let (package, project) = read_at(&root, dir, &mut record)?
        .ok_or_else(|| invalid(&dir.join("package.json"), "schema", "no package.json"))?;
    let original = bundle_manifest(&root, dir, &mut record)?;
    package.verify_hashes(dir, &original.ir_hash, original.bundle_hash.as_deref().unwrap_or(""))?;
    let ast = pipeline::parse_project(ctx, &project)?;
    drop(project);
    let ir = pipeline::check(ctx, ast)?;
    package.verify_run_once(dir, zorn_ir::is_run_once(&ir.ast))?;
    package.verify_hashes(dir, &pipeline::finalize(&ir)?.ir_hash, &package.bundle_hash)?;

    let staging = stage_dir("package-build", output.parent().expect("rebuild destination has a parent"))?;
    let report = stage_build(&ir, &staging.0)?;
    let same_profile = original.compiler_version == report.manifest.compiler_version
        && original.target == report.manifest.target && original.build == report.manifest.build;
    let bundle_hash = if same_profile { &report.bundle_hash } else { &package.bundle_hash };
    package.verify_hashes(dir, &report.manifest.ir_hash, bundle_hash)?;
    publish_staged(report, &staging, &output, out, exists, &inputs)
}

fn publish_staged(mut report: BundleReport, staging: &Scratch, output: &Path, out: &Path, exists: bool,
    inputs: &HashMap<(u64, u64), PathBuf>) -> Result<BundleReport, Failure> {

    if exists {
        let entries = fs::read_dir(&staging.0).map_err(|e| output_io(&staging.0, "read", &e))?;
        for entry in entries {
            let entry = entry.map_err(|e| output_io(&staging.0, "read", &e))?;
            let path = output.join(entry.file_name());
            match fs::metadata(&path) {
                Ok(metadata) => {
                    if let Some(input) = inputs.get(&(metadata.dev(), metadata.ino())) {
                        return Err(Failure::new(EXIT_TARGET, "E_IO",
                            format!("cannot write {}: would replace input {}", path.display(), input.display()),
                            json!({"path": path, "input": input})));
                    }
                }
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(output_io(&path, "inspect", &e)),
            }
        }
        preserve_entries(&output, &staging.0)?;
        let mode = fs::metadata(&output).map_err(|e| output_io(&output, "inspect", &e))?.permissions();
        fs::set_permissions(&staging.0, mode).map_err(|e| output_io(&staging.0, "set permissions on", &e))?;
    }

    let binary = report.binary.file_name().expect("bundle binary has a file name");
    report.binary = out.join(binary);
    report.dir = out.to_path_buf();
    let publish = |e| output_io(out, "publish rebuild", &e);
    let from = CString::new(staging.0.as_os_str().as_encoded_bytes()).map_err(|e| publish(e.into()))?;
    let to = CString::new(output.as_os_str().as_encoded_bytes()).map_err(|e| publish(e.into()))?;
    let flags = if exists { libc::RENAME_EXCHANGE } else { libc::RENAME_NOREPLACE };
    // SAFETY: both path pointers remain valid for the call. The staging path is on the destination filesystem.
    let result = unsafe { libc::renameat2(libc::AT_FDCWD, from.as_ptr(), libc::AT_FDCWD, to.as_ptr(), flags) };
    if result != 0 { return Err(publish(io::Error::last_os_error())); }
    Ok(report)
}
