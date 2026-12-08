//! Seed corpora: the conformance corpus (`tests/conformance/`) plus the hand-written adversarial
//! seeds checked in under `compiler/crates/zorn-fuzz/corpus/<target>/`.

use std::path::{Path, PathBuf};

use crate::TargetKind;

pub struct Seed {
    /// Where the seed came from, for reports.
    pub origin: String,
    pub data: Vec<u8>,
}

/// `tests/conformance/` of this repository.
pub fn default_conformance() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/conformance")
}

/// The checked-in adversarial corpus of this crate.
pub fn default_corpus() -> PathBuf { Path::new(env!("CARGO_MANIFEST_DIR")).join("corpus") }

/// Files below `dir` (recursively), sorted by path; `ext` filters by extension.
fn files(dir: &Path, ext: Option<&str>) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        for entry in entries {
            let path = entry.map_err(|e| format!("{}: {e}", dir.display()))?.path();
            if path.is_dir() {
                stack.push(path);
            } else if ext.is_none_or(|ext| path.extension().is_some_and(|e| e == ext)) {
                out.push(path);
            }
        }
    }
    out.sort();
    Ok(out)
}

fn read(path: &Path, root: &Path) -> Result<Seed, String> {
    let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let origin = path.strip_prefix(root).unwrap_or(path).display().to_string();
    Ok(Seed { origin, data })
}

/// The seeds of one target, in a deterministic order.
pub fn seeds(kind: TargetKind, conformance: &Path, corpus: &Path) -> Result<Vec<Seed>, String> {
    let root = conformance.parent().unwrap_or(conformance);
    let mut seeds = Vec::new();
    let add_zorn = |sub: &str, seeds: &mut Vec<Seed>| -> Result<(), String> {
        for path in files(&conformance.join(sub), Some("zorn"))? { seeds.push(read(&path, root)?); }
        Ok(())
    };
    let patch_dir = conformance.join("patch");
    let base_files = || -> Result<Vec<PathBuf>, String> {
        Ok(files(&patch_dir, Some("zorn"))?.into_iter().filter(|p| p.ends_with("base.zorn")).collect())
    };
    match kind {
        TargetKind::Syntax => {
            for sub in ["syntax", "check", "run", "patch"] { add_zorn(sub, &mut seeds)?; }
        }
        TargetKind::Check => {
            for sub in ["check", "run"] { add_zorn(sub, &mut seeds)?; }
            for path in base_files()? { seeds.push(read(&path, root)?); }
        }
        TargetKind::Ir => {
            for sub in ["check/pass", "run"] { add_zorn(sub, &mut seeds)?; }
            for path in base_files()? { seeds.push(read(&path, root)?); }
        }
        TargetKind::Patch => {
            for path in files(&patch_dir, Some("zorn"))?.into_iter().filter(|p| p.ends_with("patch.zorn")) {
                let dir = path.parent().unwrap();
                let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
                let mut seed = read(&path, root)?;
                let mut data = format!("{name}\n").into_bytes();
                data.append(&mut seed.data);
                seeds.push(Seed { origin: seed.origin, data });
            }
        }
    }
    if seeds.is_empty() { return Err(format!("{}: no {} seeds", conformance.display(), kind.name())); }
    let own = corpus.join(kind.name());
    if own.is_dir() {
        for path in files(&own, None)? { seeds.push(read(&path, corpus)?); }
    }
    Ok(seeds)
}
