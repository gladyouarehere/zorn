//! The standalone CLI's reuse of verified work (DESIGN.md §5.6, A90) on real hosts: the same
//! operations run cold (`ZORN_CACHE=off`) against one process and warm, with the user's
//! verified-base cache, against an equivalent process give the same verification results,
//! commits, rollbacks and retained state.
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_zorn");
const COLD: &[(&str, &str)] = &[("ZORN_CACHE", "off")];

fn fixture(name: &str) -> PathBuf { Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name) }

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A runtime directory, a private cache and test files; hosts are killed and files removed on drop.
struct Tmp {
    dir: PathBuf,
}

impl Tmp {
    fn new(tag: &str) -> Tmp {
        // Socket paths must stay below UNIX_PATH_MAX (108 bytes).
        let base = std::env::temp_dir();
        let base = if base.as_os_str().len() > 40 { PathBuf::from("/tmp") } else { base };
        let dir = base.join(format!("alreuse-{tag}-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&dir);
        for sub in ["", "rt", "cache"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
            std::fs::set_permissions(dir.join(sub), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        Tmp { dir }
    }

    /// A file in the test directory, named relative to it (the CLI runs there), so that
    /// diagnostics of both processes carry the same file label.
    fn write(&self, name: &str, text: &str) -> String {
        std::fs::write(self.dir.join(name), text).unwrap();
        name.to_string()
    }

    fn packs(&self) -> Vec<PathBuf> {
        let Ok(entries) = std::fs::read_dir(self.dir.join("cache/zorn/verified-bases")) else { return Vec::new() };
        entries.map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "pack")).collect()
    }

    /// `zorn --json …`: exactly one envelope on stdout and the expected exit code.
    fn json(&self, args: &[&str], env: &[(&str, &str)], exit: i32) -> Value {
        let (code, v) = self.envelope(args, env);
        assert_eq!(code, Some(exit), "{args:?}: {v}");
        v
    }

    fn envelope(&self, args: &[&str], env: &[(&str, &str)]) -> (Option<i32>, Value) {
        let mut cmd = Command::new(BIN);
        cmd.arg("--json").args(args).env("ZORN_RUNTIME_DIR", self.dir.join("rt")).env("XDG_CACHE_HOME", self.dir.join("cache"))
            .env_remove("ZORN_CACHE").current_dir(&self.dir).stdin(Stdio::null());
        for (k, v) in env { cmd.env(k, v); }
        let out = cmd.output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        let lines: Vec<_> = stdout.lines().collect();
        assert_eq!(lines.len(), 1, "{args:?}: {stdout}\n{}", String::from_utf8_lossy(&out.stderr));
        (out.status.code(), serde_json::from_str(lines[0]).unwrap())
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        if let Ok(entries) = std::fs::read_dir(self.dir.join("rt")) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let Some(pid) = name.strip_suffix(".json").and_then(|s| s.rsplit_once('-')).and_then(|(_, p)| p.parse::<i32>().ok()) else { continue };
                if pid != std::process::id() as i32 { unsafe { libc::kill(pid, libc::SIGKILL); } }
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A paused counter, or `None` while the production host profile is not admitted.
fn start(t: &Tmp) -> Option<Value> {
    let (code, v) = t.envelope(&["run", fixture("counter.zorn").to_str().unwrap(), "--detach", "--paused"], &[]);
    if v["ok"] == json!(true) { return Some(v["result"].clone()); }
    assert_eq!((code, &v["error"]["code"]), (Some(4), &json!("E_TARGET_UNSUPPORTED")), "{v}");
    None
}

/// Substitutes `#{{ir_hash}}` and `#{{type_hash:Name}}` from a live `inspect`.
fn template(text: &str, inspect: &Value) -> String {
    let mut text = text.replace("{{ir_hash}}", inspect["ir_hash"].as_str().unwrap());
    while let Some((_, rest)) = text.clone().split_once("{{type_hash:") {
        let (name, _) = rest.split_once("}}").unwrap();
        let hash = inspect["manifest"]["types"].as_object().unwrap().iter()
            .find(|(_, t)| t["name"] == json!(name)).map(|(h, _)| h.clone()).unwrap();
        text = text.replace(&format!("{{{{type_hash:{name}}}}}"), &hash);
    }
    text
}

/// A host reply without the fields that differ between any two processes or runs.
fn stable(mut v: Value) -> Value {
    fn strip(v: &mut Value) {
        match v {
            Value::Object(map) => {
                map.retain(|k, _| !(k.ends_with("_ms") || k.ends_with("_ns") || k.ends_with("_us") || k.contains("time")
                    || matches!(k.as_str(), "id" | "pid" | "socket" | "commit_id" | "journal" | "at")));
                map.values_mut().for_each(strip);
            }
            Value::Array(items) => items.iter_mut().for_each(strip),
            _ => {}
        }
    }
    strip(&mut v);
    v
}

#[test]
fn cold_and_warm_operations_on_equivalent_processes_agree() {
    let (cold, warm) = (Tmp::new("cold"), Tmp::new("warm"));
    let (Some(a), Some(b)) = (start(&cold), start(&warm)) else {
        eprintln!("skipped: the zorn-host profile is not admitted; live reuse tests run once it is");
        return;
    };
    assert_eq!(a["ir_hash"], b["ir_hash"]);
    let both = |name: &str, text: &str| (cold.write(name, text), warm.write(name, text));
    let state = |t: &Tmp| t.json(&["state", "counter"], &[], 0)["result"].clone();

    // verify: cold; warm with an empty cache (fetch, verify the base once, record both programs);
    // warm again (the base comes from the cache, the IR is not fetched); and with a corrupt pack.
    let inspect = cold.json(&["inspect", "counter"], &[], 0)["result"].clone();
    let (v2_cold, v2_warm) = both("v2.zorn", &template(&std::fs::read_to_string(fixture("patch_v2.zorn")).unwrap(), &inspect));
    let expected = cold.json(&["verify", "counter", &v2_cold], COLD, 0)["result"].clone();
    assert!(cold.packs().is_empty(), "a cold run records nothing");
    assert_eq!(warm.json(&["verify", "counter", &v2_warm], &[], 0)["result"], expected);
    assert_eq!(warm.packs().len(), 2, "the live base and the verified candidate");
    assert_eq!(warm.json(&["verify", "counter", &v2_warm], &[], 0)["result"], expected);
    let base_pack = warm.packs().into_iter().find(|p| p.file_name().unwrap().to_string_lossy().starts_with(a["ir_hash"].as_str().unwrap())).unwrap();
    let mut bytes = std::fs::read(&base_pack).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 0x20;
    std::fs::write(&base_pack, &bytes).unwrap();
    assert_eq!(warm.json(&["verify", "counter", &v2_warm], &[], 0)["result"], expected);

    // An invariant that fails before commit is refused the same way and changes nothing.
    let (inv_cold, inv_warm) = both("inv.zorn", &template("patch counter base #{{ir_hash}} {\n    invariant: state.step_size > 5;\n}\n", &inspect));
    let refused = cold.json(&["patch", "counter", &inv_cold], COLD, 4);
    assert_eq!(stable(warm.json(&["patch", "counter", &inv_warm], &[], 4)["error"].clone()), stable(refused["error"].clone()));
    assert_eq!(refused["error"]["code"], json!("E_INVARIANT_VIOLATION"), "{refused}");
    assert_eq!(state(&cold), state(&warm));

    // A committed migrating patch.
    let committed = cold.json(&["patch", "counter", &v2_cold], COLD, 0)["result"].clone();
    assert_eq!(stable(warm.json(&["patch", "counter", &v2_warm], &[], 0)["result"].clone()), stable(committed.clone()));
    assert_eq!(committed["new_gen"], json!(2), "{committed}");
    assert_eq!(state(&cold), state(&warm));
    let after = cold.json(&["inspect", "counter"], &[], 0)["result"].clone();
    assert_eq!(warm.json(&["inspect", "counter", "--brief"], &[], 0)["result"]["ir_hash"], after["ir_hash"]);

    // The same patch again: stale base, with the live hash as the fix, even from a warm cache.
    let stale = cold.json(&["verify", "counter", &v2_cold], COLD, 1);
    assert_eq!(warm.json(&["verify", "counter", &v2_warm], &[], 1)["diagnostics"], stale["diagnostics"]);

    // A probation trap rolls back on both.
    let (ovf_cold, ovf_warm) = both("ovf.zorn", &template(&std::fs::read_to_string(fixture("patch_overflow.zorn")).unwrap(), &after));
    let rolled = cold.json(&["patch", "counter", &ovf_cold], COLD, 4);
    assert_eq!(stable(warm.json(&["patch", "counter", &ovf_warm], &[], 4)["error"].clone()), stable(rolled["error"].clone()));
    assert_eq!((rolled["error"]["code"].clone(), rolled["error"]["details"]["rolled_back"].clone()), (json!("E_PROBATION_TRAP"), json!(true)));
    assert_eq!(state(&cold), state(&warm));
    let history = |t: &Tmp| stable(t.json(&["history", "counter"], &[], 0)["result"].clone());
    assert_eq!(history(&cold), history(&warm));
    cold.json(&["stop", "counter"], &[], 0);
    warm.json(&["stop", "counter"], &[], 0);
}

#[test]
fn corrupt_live_base_is_not_used_for_prepared_call() {
    let t = Tmp::new("prepared-corrupt");
    let (code, started) = t.envelope(&[
        "run", fixture("unit_counter.zorn").to_str().unwrap(), "--detach", "--paused", "--grant", "log",
    ], &[]);
    if started["ok"] != json!(true) {
        assert_eq!((code, &started["error"]["code"]), (Some(4), &json!("E_TARGET_UNSUPPORTED")), "{started}");
        eprintln!("skipped: the zorn-host profile is not admitted");
        return;
    }
    let before = t.json(&["inspect", "unitcounter", "--brief"], &[], 0)["result"].clone();
    assert_eq!(t.json(&["call", "unitcounter", "triple", "1", "-2", "3"], &[], 0)["result"]["value"],
        json!({"count": 41, "a": 1, "b": -2, "c": 3}));
    let pack = t.packs().into_iter().find(|p|
        p.file_name().unwrap().to_string_lossy().starts_with(before["ir_hash"].as_str().unwrap())).unwrap();
    let mut bytes = std::fs::read(&pack).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 0x20;
    std::fs::write(&pack, &bytes).unwrap();

    assert_eq!(t.json(&["call", "unitcounter", "triple", "4", "-5", "6"], &[], 0)["result"]["value"],
        json!({"count": 41, "a": 4, "b": -5, "c": 6}));
    let after = t.json(&["inspect", "unitcounter", "--brief"], &[], 0)["result"].clone();
    assert_eq!(after["ir_hash"], before["ir_hash"]);
    assert_eq!(after["generation"], before["generation"]);
    assert_eq!(t.json(&["state", "unitcounter", "--path", "count"], &[], 0)["result"]["value"], 41);
    t.json(&["stop", "unitcounter"], &[], 0);
}
