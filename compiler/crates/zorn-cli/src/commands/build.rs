//! `zorn build`: verify and build a cell bundle.

use std::path::{Path, PathBuf};

use super::Command;
use crate::args::{Args, Spec};
use crate::output::{Ctx, Outcome, Success};
use crate::pipeline;

pub const COMMAND: Command = Command {
    name: "build",
    summary: "compile a cell bundle",
    spec: Spec { usage: "zorn build <file.zorn | project.zornproj | package> [-o out.zornbundle] [--allow-native]", valued: &["-o", "--out"], flags: &["--allow-native"], positional: (1, 1) },
    run,
};

/// `counter.zorn` → `counter.zornbundle` beside it.
pub fn default_out(path: &str) -> PathBuf {
    let p = Path::new(path);
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "cell".into());
    p.with_file_name(format!("{stem}.zornbundle"))
}

fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    let path = &args.pos[0];
    let out = args.get("-o").or(args.get("--out")).map(PathBuf::from).unwrap_or_else(|| default_out(path));
    let report = if Path::new(path).is_dir() {
        pipeline::build_package(ctx, Path::new(path), &out)?
    } else {
        pipeline::build_file(ctx, path, &out, args.has("--allow-native"))?
    };
    let result = pipeline::bundle_facts(&report);
    let human = format!("built {} #{} → {}\n  binary {}\n  bundle_hash {}", report.manifest.cell_name, report.manifest.ir_hash,
        report.dir.display(), report.binary.display(), report.bundle_hash);
    Ok(Success::with_human(result, human))
}
