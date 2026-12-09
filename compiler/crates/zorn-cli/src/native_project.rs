//! Trusted, operator-selected native sources for a standalone adapter.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::json;

use crate::output::{EXIT_DIAGNOSTICS, EXIT_TARGET, EXIT_USAGE, Failure};
use crate::pipeline::Scratch;

pub const ADAPTER_FILE: &str = "native-adapter.so";

#[derive(Debug, Clone)]
pub struct NativeProject {
    /// Absolute paths to the selected C translation units.
    pub sources: Vec<PathBuf>,
    /// Bare system library names, without the `lib` prefix or file extension.
    pub libraries: Vec<String>,
    /// Binding bytes captured from pinned, operator-selected project members.
    pub bindings: Vec<(String, Vec<u8>)>,
}

/// Compile a trusted adapter separately from the verified cell bundle.
pub fn build_adapter(generated: &str, native: &NativeProject, output_dir: &Path) -> Result<PathBuf, Failure> {
    if native.sources.iter().any(|p| !p.is_absolute()) || native.libraries.iter().any(|name| {
        name.is_empty() || name.len() > 128 || name.starts_with('-') ||
            !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    }) {
        return Err(Failure::new(EXIT_USAGE, "E_USAGE", "invalid native adapter inputs", json!({"reason": "native"})));
    }
    let scratch = Scratch::new("native-adapter")?;
    for (name, contents) in [
        ("adapter.c", generated),
        ("zorn_platform.h", include_str!("../../../../runtime/include/zorn_platform.h")),
        ("zorn_callback.h", include_str!("../../../../runtime/include/zorn_callback.h")),
        ("zorn_json.h", include_str!("../../../../runtime/include/zorn_json.h")),
        ("zorn_rt.h", zorn_codegen_c::RT_HEADER),
    ] {
        let path = scratch.0.join(name);
        fs::write(&path, contents).map_err(|e| Failure::io(&path, "write", &e))?;
    }
    let cc = std::env::var("CC").ok().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "cc".into());
    let mut words = cc.split_whitespace();
    let mut command = Command::new(words.next().expect("nonempty compiler command"));
    command.args(words).args(["-std=c17", "-fPIC", "-shared", "-Wl,-z,defs", "-Wl,-z,now", "-Wl,--no-as-needed",
        "-Werror=implicit-function-declaration", "-Werror=incompatible-pointer-types", "-Werror=int-conversion"])
        .arg("-I").arg(&scratch.0).arg(scratch.0.join("adapter.c"));
    for source in &native.sources {
        if let Some(parent) = source.parent() { command.arg("-I").arg(parent); }
    }
    command.args(native.sources.iter().filter(|p| p.extension().is_some_and(|ext| ext == "c")));
    for library in &native.libraries { command.arg(format!("-l{library}")); }
    let built = scratch.0.join(ADAPTER_FILE);
    command.arg("-o").arg(&built);
    let output = command.output().map_err(|e| Failure::new(EXIT_TARGET, "E_CC_FAILED",
        format!("cannot run native adapter compiler: {e}"), json!({"cc": cc, "os_error": e.to_string()})))?;
    if !output.status.success() {
        return Err(Failure::new(EXIT_DIAGNOSTICS, "E_CC_FAILED", "native adapter compilation failed",
            json!({"cc": cc, "status": output.status.code(), "stdout": String::from_utf8_lossy(&output.stdout),
                "stderr": String::from_utf8_lossy(&output.stderr)})));
    }
    let destination = output_dir.join(ADAPTER_FILE);
    zorn_codegen_c::copy_atomic(&built, &destination).map_err(|e| Failure::io(&destination, "write", &e))?;
    Ok(destination)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adapter_uses_local_includes_and_rejects_unresolved_symbols() {
        let tmp = Scratch::new("native-test").unwrap();
        let src = tmp.0.join("src");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("local.h"), "#define ANSWER 42\n").unwrap();
        fs::write(src.join("input.c"), "#include \"local.h\"\nint native_answer(void) { return ANSWER; }\n").unwrap();
        let inputs = NativeProject { sources: vec![src.join("input.c")], libraries: vec![], bindings: vec![] };
        let generated = "#include \"zorn_platform.h\"\nextern int native_answer(void);\nint adapter(void) { return native_answer(); }\n";
        assert!(build_adapter(generated, &inputs, &tmp.0).unwrap().is_file());
        let error = build_adapter("extern int missing(void); int adapter(void) { return missing(); }\n", &inputs, &tmp.0).unwrap_err();
        assert_eq!(error.code, "E_CC_FAILED");
    }
}
