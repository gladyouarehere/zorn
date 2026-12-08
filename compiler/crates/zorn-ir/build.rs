//! The verifier toolchain identity keys reusable verification work (DESIGN.md §§3, 5.6 A90):
//! any change to the syntax, IR or checker sources, the lock file, the compiler or the build
//! profile yields a different identity, so no result of another implementation is accepted.
use std::{env, fs, path::{Path, PathBuf}, process::Command};

use sha2::{Digest, Sha256};

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() { files(&path, out); } else { out.push(path); }
    }
}

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let crates = manifest.parent().unwrap();
    let mut hasher = Sha256::new();
    hasher.update(b"zorn-toolchain/v1\0");
    for name in ["zorn-syntax", "zorn-ir", "zorn-check"] {
        let root = crates.join(name);
        for input in [root.join("src"), root.join("Cargo.toml"), root.join("build.rs")] {
            // Watching a missing file makes Cargo rerun forever; watch its parent for creation.
            println!("cargo:rerun-if-changed={}", if input.exists() { &input } else { &root }.display());
        }
        let mut paths = Vec::new();
        files(&root.join("src"), &mut paths);
        paths.extend([root.join("Cargo.toml"), root.join("build.rs")].into_iter().filter(|p| p.exists()));
        paths.sort();
        for path in paths {
            let relative = path.strip_prefix(crates).unwrap().to_string_lossy().replace('\\', "/");
            let bytes = fs::read(&path).unwrap();
            hasher.update((relative.len() as u64).to_le_bytes());
            hasher.update(relative.as_bytes());
            hasher.update((bytes.len() as u64).to_le_bytes());
            hasher.update(&bytes);
        }
    }
    let lock = crates.parent().unwrap().join("Cargo.lock");
    println!("cargo:rerun-if-changed={}", lock.display());
    hasher.update(fs::read(&lock).unwrap_or_default());
    let rustc = env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let version = Command::new(rustc).arg("-vV").output().map(|o| o.stdout).unwrap_or_default();
    hasher.update(&version);
    for key in ["PROFILE", "OPT_LEVEL", "DEBUG", "TARGET"] {
        hasher.update(key.as_bytes());
        hasher.update(env::var(key).unwrap_or_default().as_bytes());
        hasher.update([0]);
    }
    println!("cargo:rustc-env=ZORN_TOOLCHAIN_ID={:x}", hasher.finalize());
}
