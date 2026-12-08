use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

struct Workspace(PathBuf);

impl Drop for Workspace {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

impl Workspace {
    fn new() -> Self {
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("zorn-toolchain-watch-{}-{nonce}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let workspace = Self(dir);
        workspace.write("compiler/Cargo.toml", "[workspace]\nmembers = [\"crates/zorn-ir\"]\nresolver = \"3\"\n");
        for name in ["zorn-syntax", "zorn-ir", "zorn-check"] {
            let root = format!("compiler/crates/{name}");
            workspace.write(&format!("{root}/Cargo.toml"), &format!(
                "[package]\nname = \"{name}\"\nversion = \"1.0.0\"\nedition = \"2024\"\n[build-dependencies]\nsha2 = \"0.10\"\n"
            ));
            workspace.write(&format!("{root}/src/main.rs"), "fn main() { print!(\"{}\", env!(\"ZORN_TOOLCHAIN_ID\")); }\n");
        }
        workspace.write("compiler/crates/zorn-ir/build.rs", include_str!("../build.rs"));
        workspace
    }

    fn path(&self, path: &str) -> PathBuf { self.0.join(path) }

    fn write(&self, path: &str, text: &str) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn build(&self) -> (bool, String) {
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let output = Command::new(cargo)
            .args(["build", "--offline", "--message-format=json", "--manifest-path"])
            .arg(self.path("compiler/Cargo.toml"))
            .env("CARGO_TARGET_DIR", self.path("target"))
            .env("CARGO_LOG", "cargo::core::compiler::fingerprint=info")
            .output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let fresh = String::from_utf8(output.stdout).unwrap().lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .find(|message| message["reason"] == "compiler-artifact"
                && message["target"]["name"] == "zorn-ir"
                && message["target"]["kind"].as_array().unwrap().iter().any(|kind| kind == "bin"))
            .unwrap()["fresh"].as_bool().unwrap();
        let executable = self.path(&format!("target/debug/zorn-ir{}", std::env::consts::EXE_SUFFIX));
        let output = Command::new(executable).output().unwrap();
        assert!(output.status.success());
        (fresh, String::from_utf8(output.stdout).unwrap())
    }
}

#[test]
fn cargo_watches_absent_and_present_toolchain_inputs() {
    let workspace = Workspace::new();
    let (_, original) = workspace.build();
    let (fresh, unchanged) = workspace.build();
    assert!(fresh, "an unchanged toolchain was rebuilt");
    assert_eq!(original, unchanged);

    let source = "compiler/crates/zorn-syntax/src/main.rs";
    let previous = fs::read_to_string(workspace.path(source)).unwrap();
    workspace.write(source, "// changed source\n");
    assert_ne!(original, workspace.build().1);
    workspace.write(source, &previous);
    assert_eq!(original, workspace.build().1);

    let added_source = "compiler/crates/zorn-syntax/src/extra.rs";
    workspace.write(added_source, "// added source\n");
    assert_ne!(original, workspace.build().1);
    fs::remove_file(workspace.path(added_source)).unwrap();
    assert_eq!(original, workspace.build().1);

    for name in ["zorn-syntax", "zorn-check"] {
        let script = format!("compiler/crates/{name}/build.rs");
        workspace.write(&script, "fn main() {}\n");
        let (_, added) = workspace.build();
        assert_ne!(original, added, "adding {script} did not change the identity");
        workspace.write(&script, "fn main() { let _ = 1; }\n");
        assert_ne!(added, workspace.build().1, "editing {script} did not change the identity");
        fs::remove_file(workspace.path(&script)).unwrap();
        assert_eq!(original, workspace.build().1, "removing {script} did not restore the identity");
        assert!(workspace.build().0, "Cargo kept rebuilding after removing {script}");
    }
}
