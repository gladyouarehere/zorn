//! Formatting every project member must preserve the identity of the composed program.
use std::{fs, path::{Path, PathBuf}};

use zorn_cli::{output::Ctx, pipeline, project_input};
use zorn_syntax::{ProjectUnit, fmt_program, parse_modules, parse_program};

fn manifests(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            manifests(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "zornproj") {
            out.push(path);
        }
    }
}

fn checked_project(units: &[ProjectUnit], label: &str) -> (String, String) {
    let (program, diagnostics) = parse_modules(units, 0);
    let program = program.unwrap_or_else(|| panic!("{label}: {diagnostics:?}"));
    let mut ctx = Ctx::new(true, None);
    let ir = pipeline::check(&mut ctx, program)
        .unwrap_or_else(|error| panic!("{label}: {error:?}; {:?}", ctx.diagnostics));
    let finalized = pipeline::finalize(&ir).unwrap();
    (finalized.ir_hash, finalized.source)
}

#[test]
fn corpus_and_example_projects_keep_their_ir_hash() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut files = Vec::new();
    for dir in ["tests/conformance", "examples"] { manifests(&root.join(dir), &mut files); }
    files.sort();
    let mut checked = 0;
    for path in files {
        let descriptor: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        // A named library has no standalone program hash; it is checked through its dependents.
        if descriptor.get("name").is_some() { continue; }
        let label = path.to_str().unwrap();
        let project = project_input::read_project_recorded(label, |_, _| {}).unwrap();
        let before = checked_project(&project.units, label);
        let mut formatted = project.units.clone();
        for unit in &mut formatted {
            for (file, bytes) in &mut unit.members {
                let (program, diagnostics) = parse_program(&*bytes, file);
                let program = program.unwrap_or_else(|| panic!("{file}: {diagnostics:?}"));
                *bytes = fmt_program(&program).into_bytes();
            }
        }
        assert_eq!(checked_project(&formatted, label), before, "{label}");
        checked += 1;
    }
    assert!(checked >= 8, "only {checked} complete projects");
}
