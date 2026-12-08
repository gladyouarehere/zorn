//! `zorn package`: build a project and record every input it was built from.

use std::path::{Path, PathBuf};

use zorn_ir::ProgramIr;
use serde_json::{Value, json};

use super::Command;
use crate::args::{Args, Spec};
use crate::output::{Ctx, EXIT_TARGET, Failure, Outcome, Success};
use crate::package::{self, Package};
use crate::pipeline;
use crate::project_input::{self, Project};

pub const COMMAND: Command = Command {
    name: "package",
    summary: "build a project and record its inputs as a distributable package",
    spec: Spec { usage: "zorn package <project.zornproj> [-o out.zornpkg]", valued: &["-o", "--out"], flags: &[], positional: (1, 1) },
    run,
};

/// `app.zornproj` → `app.zornpkg` beside it.
fn default_out(path: &str) -> PathBuf { Path::new(path).with_extension("zornpkg") }

/// Build the bundle and record the inputs in `dir`: the bundle at its root, the input bytes under
/// `inputs/<sha256>`, and `package.json` last.
fn stage(dir: &Path, project: &Project, ir: &ProgramIr) -> Result<Package, Failure> {
    let report = package::stage_build(ir, dir)?;
    let binary_hash = package::file_hash(&report.binary)?;
    package::record(project, dir, report.manifest.ir_hash, report.bundle_hash, binary_hash, zorn_ir::is_run_once(&ir.ast))
}

fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    let path = &args.pos[0];
    if !pipeline::is_project(path) { return Err(Failure::usage("package requires an explicit .zornproj", args.usage)); }
    let out = args.get("-o").or(args.get("--out")).map(PathBuf::from).unwrap_or_else(|| default_out(path));
    if out.exists() && !out.read_dir().is_ok_and(|mut entries| entries.next().is_none()) {
        return Err(Failure::usage(format!("{} is not an empty directory", out.display()), args.usage));
    }
    let project = project_input::read_project_recorded(path, |_, _| {})?;
    let ast = pipeline::parse_project(ctx, &project)?;
    let ir = pipeline::check(ctx, ast)?;
    let recorded = project.units.iter().try_fold(project.manifests.len(), |sum, unit| sum.checked_add(unit.members.len()))
        .ok_or_else(|| Failure::new(EXIT_TARGET, "E_INPUT_RESOURCE", "package input count does not fit in usize",
            json!({"path": path, "reason": "representation", "kind": "input_count", "limit": usize::MAX})))?;
    let mut libraries = Vec::<Value>::new();
    libraries.try_reserve_exact(project.units.len() - 1).map_err(|e| project_input::allocation(path, e))?;
    libraries.extend(project.units.iter().zip(&project.versions).skip(1)
        .map(|(unit, version)| json!({"name": unit.name, "version": version})));
    // Staged beside the output and renamed into place, so a failed package leaves no output.
    let parent = out.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let staging = package::stage_dir("package", parent)?;
    let package = stage(&staging.0, &project, &ir)?;
    let result = json!({"dir": out, "ir_hash": package.ir_hash, "bundle_hash": package.bundle_hash, "run_once": package.run_once,
        "libraries": libraries, "inputs": recorded});
    let human = format!("packaged #{} → {}\n  bundle_hash {}\n  inputs {recorded}", package.ir_hash, out.display(), package.bundle_hash);
    std::fs::rename(&staging.0, &out).map_err(|e| package::output_io(&out, "publish package", &e))?;
    Ok(Success::with_human(result, human))
}
