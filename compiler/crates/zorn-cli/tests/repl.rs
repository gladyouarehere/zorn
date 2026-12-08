use std::{path::Path, process::Command};

#[test]
fn typed_arguments_and_input_sources() {
    let suite = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/e2e");
    let out = Command::new("sh").arg(suite.join("repl/arguments.sh"))
        .env("ZORN", env!("CARGO_BIN_EXE_zorn"))
        .env("E2E_LIB", suite.join("lib"))
        .output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    if out.status.code() == Some(77) { eprintln!("{stderr}"); return; }
    assert!(out.status.success(), "{stderr}");
}

#[test]
fn malformed_stdin_reports_the_submitted_location_before_connecting() {
    use std::{io::Write, process::Stdio};
    let mut child = Command::new(env!("CARGO_BIN_EXE_zorn"))
        .args(["--json", "exec", "not-a-target", "-"])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"\n\xff").unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let reply: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reply["error"]["code"], "E_LEX_INVALID_UTF8");
    let span = &reply["diagnostics"][0]["span"];
    assert_eq!(span["file"], "<exec>");
    assert_eq!(span["line"], 2);
}
