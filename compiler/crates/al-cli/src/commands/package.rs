//! `agentlang package`: build a project and record every input it was built from.

use std::path::{Path, PathBuf};

use al_ir::ProgramIr;
use serde_json::{Value, json};

use super::Command;
use crate::args::{Args, Spec};
use crate::output::{Ctx, Failure, Outcome, Success};
use crate::package::{self, Package};
use crate::pipeline;
use crate::project_input::{self, Project};

pub const COMMAND: Command = Command {
    name: "package",
    summary: "build a project and record its inputs as a distributable package",
    spec: Spec { usage: "agentlang package <project.alproj> [-o out.alpkg]", valued: &["-o", "--out"], flags: &[], positional: (1, 1) },
    run,
};

/// `app.alproj` → `app.alpkg` beside it.
fn default_out(path: &str) -> PathBuf { Path::new(path).with_extension("alpkg") }

/// Build the bundle and record the inputs in `dir`: the bundle at its root, the input bytes under
/// `inputs/<sha256>`, and `package.json` last.
fn stage(dir: &Path, project: &Project, ir: &ProgramIr) -> Result<Package, Failure> {
    let report = pipeline::build(ir, dir)?;
    let inputs = dir.join("inputs");
    std::fs::create_dir(&inputs).map_err(|e| Failure::io(&inputs, "create", &e))?;
    let binary_hash = package::file_hash(&report.binary)?;
    let package = package::record(project, &inputs, report.manifest.ir_hash, report.bundle_hash, binary_hash, al_ir::is_run_once(&ir.ast))?;
    let text = serde_json::to_vec_pretty(&package).map_err(|e| Failure::internal(format!("cannot encode package.json: {e}")))?;
    let descriptor = dir.join("package.json");
    std::fs::write(&descriptor, text).map_err(|e| Failure::io(&descriptor, "write", &e))?;
    Ok(package)
}

fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    let path = &args.pos[0];
    if !pipeline::is_project(path) { return Err(Failure::usage("package requires an explicit .alproj", args.usage)); }
    let out = args.get("-o").or(args.get("--out")).map(PathBuf::from).unwrap_or_else(|| default_out(path));
    if out.exists() && !out.read_dir().is_ok_and(|mut entries| entries.next().is_none()) {
        return Err(Failure::usage(format!("{} is not an empty directory", out.display()), args.usage));
    }
    let project = project_input::read_project_recorded(path, |_, _| {})?;
    let ast = pipeline::parse_project(ctx, &project)?;
    let ir = pipeline::check(ctx, ast)?;
    // Staged beside the output and renamed into place, so a failed package leaves no output.
    let parent = out.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let staging = pipeline::Scratch::in_dir("package", parent)?;
    let package = stage(&staging.0, &project, &ir)?;
    std::fs::rename(&staging.0, &out).map_err(|e| Failure::io(&out, "publish package", &e))?;
    let libraries: Vec<Value> = project.units.iter().zip(&project.versions).skip(1)
        .map(|(unit, version)| json!({"name": unit.name, "version": version})).collect();
    let recorded: usize = project.manifests.len() + project.units.iter().map(|unit| unit.members.len()).sum::<usize>();
    let result = json!({"dir": out, "ir_hash": package.ir_hash, "bundle_hash": package.bundle_hash, "run_once": package.run_once,
        "libraries": libraries, "inputs": recorded});
    let human = format!("packaged #{} → {}\n  bundle_hash {}\n  inputs {recorded}", package.ir_hash, out.display(), package.bundle_hash);
    Ok(Success::with_human(result, human))
}
