//! Confined managed build jobs (DESIGN.md §8.5.1). These tests run real bubblewrap namespaces and
//! the production C compiler. A host without a working bubblewrap sandbox fails them: the sandbox
//! is a deployment prerequisite of the managed release, and its absence is not a passing result.
//! Set `ZORN_MANAGED_SANDBOX_UNAVAILABLE=acknowledged` to report such a host as UNAVAILABLE
//! (printed on stderr, never counted as an isolation pass) instead of failing.

use std::fs;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use zorn_cli::managed_build::{Job, Limits, Profile, run, run_cached};
use zorn_cli::managed_wire::RESPONSE_FRAME_LIMIT;
use zorn_cli::output::Ctx;
use zorn_cli::pipeline::{self, Scratch};
use zorn_cli::reuse_store::Store;
use zorn_syntax::FileKind;
use serde_json::{Value, json};

const SEED: &str = include_str!("fixtures/counter.zorn");
const MIGRATE: &str = include_str!("fixtures/patch_v2.zorn");
const BWRAP: &str = "/usr/bin/bwrap";

fn release_profile() -> Profile {
    Profile::system(BWRAP, env!("CARGO_BIN_EXE_zorn-build-job"), env!("CARGO_BIN_EXE_zorn-build-worker"))
}

/// The release profile, or `None` after printing why the deployment prerequisite is unavailable
/// on this host (only when explicitly acknowledged).
fn profile() -> Option<Profile> {
    let p = release_profile();
    let mut probe = Command::new(BWRAP);
    probe.args(["--unshare-all", "--unshare-user", "--disable-userns", "--die-with-parent"]);
    for root in &p.roots { probe.arg("--ro-bind").arg(root).arg(root); }
    for (link, target) in &p.links { probe.arg("--symlink").arg(target).arg(link); }
    let probe = probe.args(["--size", "65536", "--tmpfs", "/job", "/usr/bin/true"]).output();
    let problem = match (&probe, p.validate(&[])) {
        (Ok(out), Ok(())) if out.status.success() => return Some(p),
        (Err(e), _) => format!("cannot run {BWRAP}: {e}"),
        (Ok(out), Ok(())) => format!("bubblewrap cannot create the sandbox: {}", String::from_utf8_lossy(&out.stderr)),
        (_, Err(f)) => format!("{}: {}", f.message, f.details),
    };
    if std::env::var("ZORN_MANAGED_SANDBOX_UNAVAILABLE").as_deref() == Ok("acknowledged") {
        eprintln!("UNAVAILABLE (deployment prerequisite, not an isolation pass): {problem}");
        return None;
    }
    panic!("managed build sandbox unavailable: {problem}");
}

fn standalone(src: &str) -> (zorn_ir::ProgramIr, zorn_ir::FinalIr) {
    let mut ctx = Ctx::new(true, None);
    let ast = pipeline::parse_bytes(&mut ctx, src.as_bytes(), "<seed>").unwrap();
    let ir = pipeline::check(&mut ctx, ast).unwrap();
    let finalized = pipeline::finalize(&ir).unwrap();
    (ir, finalized)
}

fn template(text: &str, base: &zorn_ir::FinalIr) -> String {
    text.replace("{{ir_hash}}", &base.ir_hash).replace("{{type_hash:CounterState}}", &base.manifest.state_type_hash)
}

fn seed() -> Job { Job::Seed { source: SEED.into(), granted: vec![] } }

fn patch(base: &zorn_ir::FinalIr, text: &str) -> Job {
    Job::Patch { base_source: base.source.clone(), base_ir_hash: serde_json::from_value(json!(base.ir_hash)).unwrap(),
        granted: vec![], source: template(text, base) }
}

fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, format!("#!/bin/bash\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn slow_cache_reader(p: &Profile, dir: &Path) -> Profile {
    let mut p = p.clone();
    let runner = p.runner.clone();
    p.roots.push(runner.parent().unwrap().to_owned());
    p.runner = script(dir, "slow-cache-reader", &format!(
        "if [ \"$1\" = \"--cache-read\" ]; then : > '{}/cache-read-started'; exec /usr/bin/sleep 30; fi\nexec '{}' \"$@\"",
        dir.display(), runner.display()));
    p.limits.wall = Duration::from_secs(4);
    p
}

/// Host processes whose command line contains `marker`.
fn survivors(marker: &str) -> Vec<String> {
    let me = std::process::id().to_string();
    fs::read_dir("/proc").unwrap().filter_map(Result::ok).filter_map(|e| {
        let pid = e.file_name().to_string_lossy().into_owned();
        if !pid.bytes().all(|b| b.is_ascii_digit()) || pid == me { return None; }
        let cmd = fs::read(e.path().join("cmdline")).ok()?;
        String::from_utf8_lossy(&cmd).contains(marker).then(|| format!("{pid}: {}", String::from_utf8_lossy(&cmd)))
    }).collect()
}

/// Nothing at or beside `dest`: neither the bundle nor a partial publication.
fn nothing_published(dest: &Path) {
    assert!(fs::symlink_metadata(dest).is_err(), "{dest:?} exists");
    let name = dest.file_name().unwrap().to_string_lossy().into_owned();
    let partial: Vec<_> = fs::read_dir(dest.parent().unwrap()).unwrap().filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().contains(&name)).collect();
    assert!(partial.is_empty(), "{partial:?}");
}

fn reason(r: &zorn_cli::managed_build::Rejected) -> (&str, &str, &str) {
    let d = &r.failure.details;
    (r.failure.code.as_str(), d["reason"].as_str().unwrap_or(""), d["limit"].as_str().unwrap_or(""))
}

fn cache_entries(root: &Path) -> Vec<PathBuf> {
    let mut entries: Vec<_> = fs::read_dir(root.join("verified-bases")).unwrap()
        .map(|e| e.unwrap().path()).collect();
    entries.sort();
    entries
}

#[test]
fn cached_legacy_jobs_match_cold_and_reject_stale_or_failed_jobs() {
    let Some(p) = profile() else { return };
    let t = Scratch::new("mb-cache").unwrap();
    let cache = Store::at(&t.0).unwrap();
    let (_, base) = standalone(SEED);
    let cold = run_cached(&p, &patch(&base, MIGRATE), None, &[], None).unwrap();
    run_cached(&p, &seed(), None, &[], Some(&cache)).unwrap();
    assert!(!cache.load(&base.ir_hash).expect("successful seed must warm the cache")
        .certificates.expect("cached seed must have certificates").units.is_empty());
    let warm = run_cached(&p, &patch(&base, MIGRATE), None, &[], Some(&cache)).unwrap();
    assert_eq!((warm.facts, warm.diagnostics), (cold.facts, cold.diagnostics));

    let cold_dir = t.0.join("cold.zornbundle");
    let warm_dir = t.0.join("warm.zornbundle");
    let cold = run_cached(&p, &patch(&base, MIGRATE), Some(&cold_dir), &[], None).unwrap();
    let warm = run_cached(&p, &patch(&base, MIGRATE), Some(&warm_dir), &[], Some(&cache)).unwrap();
    assert_eq!((warm.facts, warm.diagnostics), (cold.facts, cold.diagnostics));
    for file in ["ir.json", "manifest.json", "source.zorn"] {
        assert_eq!(fs::read(cold_dir.join(file)).unwrap(), fs::read(warm_dir.join(file)).unwrap(), "{file}");
    }
    let manifest: Value = serde_json::from_slice(&fs::read(warm_dir.join("manifest.json")).unwrap()).unwrap();
    let cap_source = SEED.replace("caps: [];", "caps: [log];");
    let granted = Job::Seed { source: cap_source.clone(), granted: vec!["log".into()] };
    run_cached(&p, &granted, None, &[], Some(&cache)).unwrap();
    let denied = Job::Seed { source: cap_source, granted: vec![] };
    assert_eq!(run_cached(&p, &denied, None, &[], Some(&cache)).unwrap_err().failure.code, "E_CAP_NOT_GRANTED");
    assert_eq!(manifest["base_ir_hash"], base.ir_hash);

    let before = cache_entries(&t.0);
    let stale = Job::Patch { base_source: base.source.clone(), base_ir_hash: serde_json::from_value(json!("0".repeat(64))).unwrap(),
        granted: vec![], source: template(MIGRATE, &base) };
    let r = run_cached(&p, &stale, None, &[], Some(&cache)).unwrap_err();
    assert_eq!(r.failure.code, "E_PATCH_STALE_BASE");
    let bad = MIGRATE.replace("multiplier: 2, ..old", "multiplier: false, ..old");
    let r = run_cached(&p, &patch(&base, &bad), None, &[], Some(&cache)).unwrap_err();
    assert!(!r.diagnostics.is_empty());
    let mut limited = p.clone();
    limited.limits.scratch = 64 << 10;
    assert!(run_cached(&limited, &patch(&base, MIGRATE), Some(&t.0.join("failed.zornbundle")), &[], Some(&cache)).is_err());
    assert_eq!(cache_entries(&t.0), before);
}

#[test]
fn damaged_cache_falls_back_to_cold_verification() {
    let Some(p) = profile() else { return };
    let t = Scratch::new("mb-cache-damage").unwrap();
    let cache = Store::at(&t.0).unwrap();
    let (_, base) = standalone(SEED);
    let expected = run_cached(&p, &patch(&base, MIGRATE), None, &[], None).unwrap();
    run_cached(&p, &seed(), None, &[], Some(&cache)).unwrap();
    let pack = cache_entries(&t.0).into_iter().next().unwrap();
    let original = fs::read(&pack).unwrap();
    for damage in ["corrupt", "truncated", "foreign", "over-quota"] {
        fs::write(&pack, &original).unwrap();
        match damage {
            "corrupt" => { let mut bytes = original.clone(); *bytes.last_mut().unwrap() ^= 1; fs::write(&pack, bytes).unwrap(); }
            "truncated" => fs::write(&pack, &original[..original.len() / 2]).unwrap(),
            "foreign" => {
                let mut bytes = original.clone();
                let pos = bytes.windows(b"\"toolchain\":\"".len()).position(|w| w == b"\"toolchain\":\"").unwrap()
                    + b"\"toolchain\":\"".len();
                bytes[pos] = if bytes[pos] == b'a' { b'b' } else { b'a' };
                fs::write(&pack, bytes).unwrap();
            }
            "over-quota" => fs::OpenOptions::new().write(true).open(&pack).unwrap().set_len((1 << 30) + 1).unwrap(),
            _ => unreachable!(),
        }
        let actual = run_cached(&p, &patch(&base, MIGRATE), None, &[], Some(&cache)).unwrap();
        assert_eq!((&actual.facts, &actual.diagnostics), (&expected.facts, &expected.diagnostics), "{damage}");
    }
    fs::remove_dir_all(t.0.join("verified-bases")).unwrap();
    fs::write(t.0.join("verified-bases"), b"not a directory").unwrap();
    let actual = run_cached(&p, &patch(&base, MIGRATE), None, &[], Some(&cache)).unwrap();
    assert_eq!((actual.facts, actual.diagnostics), (expected.facts, expected.diagnostics));
}

#[test]
fn slow_cache_validation_falls_back_within_the_legacy_job_deadline() {
    let Some(p) = profile() else { return };
    let t = Scratch::new("mb-cache-deadline").unwrap();
    let cache = Store::at(&t.0).unwrap();
    let (_, base) = standalone(SEED);
    let expected = run_cached(&p, &patch(&base, MIGRATE), None, &[], None).unwrap();
    run_cached(&p, &seed(), None, &[], Some(&cache)).unwrap();
    let slow = slow_cache_reader(&p, &t.0);
    let start = Instant::now();
    let actual = run_cached(&slow, &patch(&base, MIGRATE), None, &[], Some(&cache)).unwrap();
    assert!(t.0.join("cache-read-started").exists());
    assert!(start.elapsed() < slow.limits.wall + Duration::from_secs(1));
    assert_eq!((actual.facts, actual.diagnostics), (expected.facts, expected.diagnostics));
}

#[test]
fn slow_cache_publication_does_not_fail_a_successful_job() {
    let Some(p) = profile() else { return };
    let t = Scratch::new("mb-cache-publish-deadline").unwrap();
    let cache = Store::at(&t.0).unwrap();
    let mut slow = p.clone();
    let runner = slow.runner.clone();
    slow.roots.push(runner.parent().unwrap().to_owned());
    slow.runner = script(&t.0, "slow-cache-publisher", &format!(
        "if [ \"$1\" = \"--cache-publish\" ]; then : > '{}/cache-publish-started'; exec /usr/bin/sleep 30; fi\nexec '{}' \"$@\"",
        t.0.display(), runner.display()));
    slow.limits.wall = Duration::from_secs(4);
    let start = Instant::now();
    let built = run_cached(&slow, &seed(), None, &[], Some(&cache)).unwrap();
    assert_eq!(built.facts["ir_hash"], standalone(SEED).1.ir_hash);
    assert!(t.0.join("cache-publish-started").exists());
    assert!(start.elapsed() < slow.limits.wall + Duration::from_secs(1));
    assert!(cache_entries(&t.0).is_empty());
}

#[test]
fn real_migration_builds_in_the_release_profile() {
    let Some(p) = profile() else { return };
    assert_eq!(p.limits, Limits::default());
    let out = Scratch::new("mb-real").unwrap();
    let (ir, base) = standalone(SEED);

    let verified = run(&p, &seed(), None, &[]).unwrap();
    assert_eq!(verified.facts["ir_hash"], base.ir_hash);
    assert!(verified.bundle.is_none());

    let seed_dir = out.0.join("seed.zornbundle");
    let built = run(&p, &seed(), Some(&seed_dir), &[]).unwrap();
    assert_eq!(built.facts, verified.facts);
    assert_eq!(built.bundle.as_deref(), Some(seed_dir.as_path()));

    let text = template(MIGRATE, &base);
    let (ast, _) = zorn_syntax::parse_program(text.as_bytes(), "<patch>");
    let FileKind::Patch(decl) = ast.unwrap().kind else { unreachable!() };
    let expected = zorn_check::verify_patch(&ir, &[], &[], &decl, zorn_check::Platform::base(), &Default::default())
        .merged.unwrap();
    let dest = out.0.join("migration.zornbundle");
    let built = run(&p, &patch(&base, MIGRATE), Some(&dest), &[]).unwrap();
    assert_eq!(built.facts["ir_hash"], expected.ir_hash);
    assert_eq!(built.facts["added_caps"], json!([]));
    assert_ne!(expected.manifest.state_type_hash, base.manifest.state_type_hash, "the fixture migrates");
    let m: Value = serde_json::from_slice(&fs::read(dest.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(m["ir_hash"], expected.ir_hash);
    assert_eq!(m["base_ir_hash"], base.ir_hash);
    let so = dest.join(m["binary"].as_str().unwrap());
    let elf = fs::read(&so).unwrap();
    assert_eq!(&elf[..4], b"\x7fELF");
    assert_eq!(fs::read_to_string(dest.join("source.zorn")).unwrap(), expected.source);
    assert_eq!(fs::metadata(&dest).unwrap().permissions().mode() & 0o777, 0o700);
    let nm = Command::new("nm").args(["-D", "--defined-only"]).arg(&so).output().unwrap();
    assert!(String::from_utf8_lossy(&nm.stdout).contains("zorn_cell_describe"));
    let names: Vec<_> = fs::read_dir(&out.0).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(names.len(), 2, "{names:?}");

    // An existing destination is never replaced.
    let r = run(&p, &seed(), Some(&dest), &[]).unwrap_err();
    assert_eq!(r.failure.code, "E_IO");
}

#[test]
#[ignore = "two system C compilers and the release build sandbox required"]
fn confined_split_patch_matches_standalone_with_both_compilers() {
    let mut profile = release_profile();
    let out = Scratch::new("mb-fragments").unwrap();
    let mut source = SEED.replace("s.count + s.step_size", "rule_0(s.count)");
    for i in 0..32 {
        source.push_str(&format!("\nfn rule_{i}(x: i64) -> i64 {{ return rule_{}(x); }}\n", i + 1));
    }
    let leaf = "fn rule_32(x: i64) -> i64 { return x + 1; }";
    source.push_str(leaf);
    let (_, base) = standalone(&source);
    let edit = leaf.replace("+ 1", "+ 2");
    let (_, expected) = standalone(&source.replace(leaf, &edit));
    let job = patch(&base, &format!("patch counter base #{} {{ {edit} }}", base.ir_hash));
    let cross = patch(&base, &format!("patch counter base #{} {{ \
        fn rule_31(x: i64) -> i64 {{ return rule_32(x, 3); }} \
        fn rule_32(x: i64, n: i64) -> i64 {{ return x + n; }} }}", base.ir_hash));
    for cc in ["gcc", "clang"] {
        profile.cc = Path::new("/usr/bin").join(cc);
        let cache_dir = out.0.join(format!("{cc}-cache"));
        let cache = Store::at(&cache_dir).unwrap();
        let seed = Job::Seed { source: source.clone(), granted: vec![] };
        run_cached(&profile, &seed, Some(&out.0.join(format!("{cc}-seed"))), &[], Some(&cache)).unwrap();
        let snapshot = || zorn_codegen_c::native_cache::snapshot(&cache_dir, 2 << 20);
        assert!(snapshot().is_some(), "{cc} seed did not publish native fragments");
        let cold_dir = out.0.join(format!("{cc}-cold"));
        let warm_dir = out.0.join(format!("{cc}-warm"));
        let cold = run_cached(&profile, &job, Some(&cold_dir), &[], None).unwrap();
        let warm = run_cached(&profile, &job, Some(&warm_dir), &[], Some(&cache)).unwrap();
        assert_eq!((cold.facts, cold.diagnostics), (warm.facts.clone(), warm.diagnostics));
        let m: Value = serde_json::from_slice(&fs::read(warm_dir.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(warm.facts["ir_hash"], expected.ir_hash);
        assert_eq!(m["base_ir_hash"], base.ir_hash);
        assert_eq!(fs::read(warm_dir.join("ir.json")).unwrap(), expected.ir_json);
        assert!(m["build"]["cc"].as_str().unwrap().starts_with(cc), "{m}");
        for file in ["generated.c", "ir.json", "manifest.json", "source.zorn"] {
            assert_eq!(fs::read(cold_dir.join(file)).unwrap(), fs::read(warm_dir.join(file)).unwrap(), "{cc}: {file}");
        }
        let cold_cross = out.0.join(format!("{cc}-cold-cross"));
        let warm_cross = out.0.join(format!("{cc}-warm-cross"));
        let a = run_cached(&profile, &cross, Some(&cold_cross), &[], None).unwrap();
        let b = run_cached(&profile, &cross, Some(&warm_cross), &[], Some(&cache)).unwrap();
        assert_eq!((a.facts, a.diagnostics), (b.facts, b.diagnostics));
        assert_eq!(fs::read(cold_cross.join("generated.c")).unwrap(), fs::read(warm_cross.join("generated.c")).unwrap());
        let before = snapshot().unwrap();
        let stale = Job::Patch { base_source: base.source.clone(), base_ir_hash: serde_json::from_value(json!("0".repeat(64))).unwrap(),
            granted: vec![], source: format!("patch counter base #{} {{ {edit} }}", base.ir_hash) };
        assert_eq!(run_cached(&profile, &stale, Some(&out.0.join(format!("{cc}-stale"))), &[], Some(&cache))
            .unwrap_err().failure.code, "E_PATCH_STALE_BASE");
        assert_eq!(snapshot().unwrap(), before);
        for entry in fs::read_dir(cache_dir.join("native-fragments")).unwrap() {
            fs::write(entry.unwrap().path(), b"truncated").unwrap();
        }
        let fallback_dir = out.0.join(format!("{cc}-fallback"));
        let fallback = run_cached(&profile, &job, Some(&fallback_dir), &[], Some(&cache)).unwrap();
        assert_eq!(fallback.facts, warm.facts);
        assert_eq!(fs::read(fallback_dir.join("generated.c")).unwrap(), fs::read(cold_dir.join("generated.c")).unwrap());
        assert!(snapshot().is_some(), "{cc} did not replace damaged fragments");
        let native_cache = cache_dir.join("native-fragments");
        fs::remove_dir_all(&native_cache).unwrap();
        fs::write(&native_cache, b"not a directory").unwrap();
        let unusable = run_cached(&profile, &job, Some(&out.0.join(format!("{cc}-unusable"))), &[], Some(&cache)).unwrap();
        assert_eq!(unusable.facts, warm.facts);
    }
}

#[test]
fn compiler_rejections_keep_their_diagnostics_and_publish_nothing() {
    let Some(p) = profile() else { return };
    let out = Scratch::new("mb-reject").unwrap();
    let (_, base) = standalone(SEED);
    let dest = out.0.join("x.zornbundle");
    let bad = MIGRATE.replace("multiplier: 2, ..old", "multiplier: false, ..old");
    let r = run(&p, &patch(&base, &bad), Some(&dest), &[]).unwrap_err();
    assert_eq!(r.failure.exit, 1);
    assert!(!r.diagnostics.is_empty());
    assert_eq!(r.diagnostics[0]["code"], r.failure.code.as_str());
    nothing_published(&dest);
    let stale = Job::Patch { base_source: base.source.clone(), base_ir_hash: serde_json::from_value(json!("0".repeat(64))).unwrap(),
        granted: vec![], source: template(MIGRATE, &base) };
    let r = run(&p, &stale, Some(&dest), &[]).unwrap_err();
    assert_eq!((r.failure.code.as_str(), r.failure.exit), ("E_PATCH_STALE_BASE", 4));
    nothing_published(&dest);
}

#[test]
fn a_probe_under_the_same_launcher_sees_no_store_descriptors_or_network() {
    let Some(mut p) = profile() else { return };
    let t = Scratch::new("mb-probe").unwrap();
    let store = t.0.join("store");
    fs::create_dir(&store).unwrap();
    fs::write(store.join("journal"), "secret").unwrap();
    let home = std::env::var("HOME").unwrap_or_else(|_| "/home".into());
    let (_, base) = standalone(SEED);
    let cache_dir = t.0.join("cache");
    let cache = Store::at(&cache_dir).unwrap();
    run_cached(&p, &seed(), None, &[], Some(&cache)).unwrap();

    // An inherited agent channel: a connected socket without FD_CLOEXEC, as `--agent-fd` is.
    let (agent, _peer) = std::os::unix::net::UnixStream::pair().unwrap();
    // SAFETY: clearing FD_CLOEXEC on a descriptor this test owns.
    unsafe { libc::fcntl(agent.as_raw_fd(), libc::F_SETFD, 0) };
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let abstract_name = format!("zorn-probe-{}", std::process::id());
    let addr = <std::os::unix::net::SocketAddr as std::os::linux::net::SocketAddrExt>::from_abstract_name(abstract_name.as_bytes()).unwrap();
    let _unix = std::os::unix::net::UnixListener::bind_addr(&addr).unwrap();

    let body = format!(r#"
fds=$(ls /proc/self/fd | tr '\n' ' ')
env=$(tr '\0' '\n' < /proc/$$/environ | cut -d= -f1 | sort | tr '\n' ' ')
seen=""
for x in "{store}" "{store}/journal" "{home}" /tmp /run/user /etc/passwd "{root}" "{cache}"; do [ -e "$x" ] && seen="$seen $x"; done
tcp=refused; (exec 3<>/dev/tcp/127.0.0.1/{port}) 2>/dev/null && tcp=open
ifaces=$(tail -n +3 /proc/net/dev | cut -d: -f1 | tr -d ' ' | tr '\n' ' ')
abstract=$(grep -c "{abstract_name}" /proc/net/unix)
writable=""
for d in / /usr /usr/bin /dev /dev/shm /run /run/zorn /proc/self /job /job/work /job/tmp; do
  touch "$d/.w" 2>/dev/null && writable="$writable $d"
done
proc=$(awk '$2 == "/proc" {{ split($4, opts, ","); print opts[1] }}' /proc/mounts)
printf '{{"ok":true,"result":{{"cell":"counter","ir_hash":"{ir_hash}","state_type_hash":"{state_hash}","added_caps":[],"fds":"%s","env":"%s","seen":"%s","tcp":"%s","ifaces":"%s","abstract":"%s","writable":"%s","as":"%s","fsize":"%s","uidmap":"%s","proc":"%s"}},"diagnostics":[]}}' \
  "$fds" "$env" "$seen" "$tcp" "$ifaces" "$abstract" "$writable" "$(ulimit -v)" "$(ulimit -f)" "$(head -c 200 /proc/self/uid_map | tr -s ' ' | tr -d '\n')" "$proc"
"#, store = store.display(), home = home, root = t.0.display(), cache = cache_dir.display(), ir_hash = base.ir_hash, state_hash = base.manifest.state_type_hash);
    p.worker = script(&t.0, "probe", &body);
    let built = run_cached(&p, &seed(), None, &[&store, &cache_dir], Some(&cache)).unwrap();
    let f = &built.facts;
    // 0-2 are stdio; 3 is the directory `ls` reads. Nothing else is inherited.
    assert_eq!(f["fds"], "0 1 2 3 ", "{f}");
    assert_eq!(f["env"], "CC HOME LANG LC_ALL PATH PWD TMPDIR ZORN_CACHE ", "{f}");
    assert_eq!(f["seen"], "", "{f}");
    assert_eq!(f["tcp"], "refused", "{f}");
    assert_eq!(f["ifaces"], "lo ", "{f}");
    assert_eq!(f["abstract"], "0", "{f}");
    assert_eq!(f["writable"], " /job /job/work /job/tmp", "{f}");
    assert_eq!(f["proc"], "ro", "{f}");
    assert_eq!(f["as"], ((1u64 << 30) / 1024).to_string(), "{f}");
    assert_eq!(f["fsize"], ((64u64 << 20) / 1024).to_string(), "{f}");
    assert!(listener.set_nonblocking(true).is_ok() && listener.accept().is_err(), "the probe reached the host network");
    drop(agent);
}

#[test]
fn wall_deadline_kills_and_reaps_the_whole_job() {
    let Some(mut p) = profile() else { return };
    let t = Scratch::new("mb-wall").unwrap();
    let marker = format!("zorn-wall-{}", std::process::id());
    p.worker = script(&t.0, "probe", &format!("(exec -a {marker} sleep 1000) & setsid bash -c 'exec -a {marker} sleep 1000' & exec -a {marker} sleep 1000"));
    p.limits.wall = Duration::from_millis(1500);
    let dest = t.0.join("out.zornbundle");
    let start = Instant::now();
    let r = run(&p, &seed(), Some(&dest), &[]).unwrap_err();
    assert_eq!(reason(&r), ("E_CC_FAILED", "build_limit", "wall"), "{:?}", r.failure);
    assert!(start.elapsed() < Duration::from_secs(5));
    nothing_published(&dest);
    let deadline = Instant::now() + Duration::from_secs(2);
    while !survivors(&marker).is_empty() && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(20)); }
    assert_eq!(survivors(&marker), Vec::<String>::new());
}

#[test]
fn reply_and_stream_ceilings_stop_the_job() {
    let Some(mut p) = profile() else { return };
    let t = Scratch::new("mb-output").unwrap();
    let marker = format!("zorn-flood-{}", std::process::id());
    p.limits.reply = 64 << 10;
    p.worker = script(&t.0, "probe", &format!("printf '{{\"ok\":true,\"diagnostics\":[],\"result\":{{\"x\":\"'; head -c 300000 /dev/zero | tr '\\0' a; exec -a {marker} sleep 1000"));
    let dest = t.0.join("out.zornbundle");
    let r = run(&p, &seed(), Some(&dest), &[]).unwrap_err();
    assert_eq!(reason(&r), ("E_CC_FAILED", "build_limit", "reply"), "{:?}", r.failure);
    nothing_published(&dest);
    assert_eq!(survivors(&marker), Vec::<String>::new());

    // A runner that floods the channel past reply + scratch is killed, whatever it claims.
    p.limits = Limits { scratch: 1 << 20, ..p.limits };
    p.runner = script(&t.0, "flood", &format!("printf 'ZRJOB1\\n\\0'; exec -a {marker} cat /dev/zero"));
    let r = run(&p, &seed(), Some(&dest), &[]).unwrap_err();
    assert_eq!(reason(&r), ("E_CC_FAILED", "build_limit", "output"), "{:?}", r.failure);
    nothing_published(&dest);
    assert_eq!(survivors(&marker), Vec::<String>::new());
}

#[test]
fn scratch_ceiling_fails_a_real_build_without_publishing() {
    let Some(mut p) = profile() else { return };
    let t = Scratch::new("mb-scratch").unwrap();
    p.limits.scratch = 64 << 10;
    let dest = t.0.join("out.zornbundle");
    let r = run(&p, &seed(), Some(&dest), &[]).unwrap_err();
    assert_eq!(reason(&r), ("E_CC_FAILED", "build_limit", "scratch"), "{:?}", r.failure);
    nothing_published(&dest);
    // Verification alone fits the same ceiling: only native output needs scratch.
    run(&p, &seed(), None, &[]).unwrap();
}

#[test]
fn release_profile_binds_the_toolchain_symlink_closure() {
    let p = release_profile();
    let mut pending = vec![PathBuf::from("/usr/bin/ld"), PathBuf::from("/usr/bin/cc")];
    while let Some(path) = pending.pop() {
        let Ok(target) = fs::read_link(&path) else { continue };
        let target = if target.is_absolute() { target } else { path.parent().unwrap().join(target) };
        assert!(p.roots.iter().any(|root| target.starts_with(root)),
            "{path:?} resolves to {target:?}, outside the sandbox roots {:?}", p.roots);
        pending.push(target);
    }
}

#[test]
fn oversized_encoded_job_is_rejected_before_launch() {
    let p = release_profile();
    // The test exercises the private encoded limit, not the public input or canonical-source cap.
    let job = Job::Seed { source: "\x01".repeat(RESPONSE_FRAME_LIMIT / 6 + 1), granted: vec![] };
    let t = Scratch::new("mb-request").unwrap();
    let dest = t.0.join("out.zornbundle");
    let r = run(&p, &job, Some(&dest), &[]).unwrap_err();
    assert_eq!(reason(&r), ("E_CC_FAILED", "build_limit", "request"), "{:?}", r.failure);
    nothing_published(&dest);
}

#[test]
fn missing_or_failing_isolation_refuses_to_build() {
    let Some(p) = profile() else { return };
    let t = Scratch::new("mb-iso").unwrap();
    let dest = t.0.join("out.zornbundle");
    let unavailable = |p: &Profile| {
        let r = run(p, &seed(), Some(&dest), &[&t.0.join("store")]).unwrap_err();
        assert_eq!(reason(&r).0, "E_CC_FAILED", "{:?}", r.failure);
        assert_eq!(reason(&r).1, "isolation_unavailable", "{:?}", r.failure);
        nothing_published(&dest);
        r
    };
    let missing = Profile { bwrap: t.0.join("bwrap"), ..p.clone() };
    unavailable(&missing);
    // A sandbox that cannot be set up (here: user namespaces denied) never runs the job.
    let marker = t.0.join("ran");
    let denied = Profile { bwrap: script(&t.0, "bwrap-denied", &format!("echo 'bwrap: setting up uid map: Permission denied' >&2; touch {}; exit 1", marker.display())), ..p.clone() };
    let r = unavailable(&denied);
    assert!(r.failure.details["stderr"].as_str().unwrap().contains("uid map"));
    // Real bubblewrap failing its own setup.
    let broken = Profile { links: vec![(PathBuf::from("/usr"), PathBuf::from("elsewhere"))], ..p.clone() };
    unavailable(&broken);
    let empty = t.0.join("empty");
    fs::create_dir(&empty).unwrap();
    let no_nm = Profile { path: vec![empty.clone()], roots: vec![PathBuf::from("/usr"), empty], ..p.clone() };
    let r = unavailable(&no_nm);
    assert_eq!(r.failure.details["tool"], "nm");
    let store_visible = Profile { roots: vec![PathBuf::from("/usr"), t.0.clone()], ..p.clone() };
    unavailable(&store_visible);
    let loose = Profile { limits: Limits { wall: Duration::from_secs(11), ..Limits::default() }, ..p.clone() };
    unavailable(&loose);
}

#[test]
fn invalid_toolchain_path_is_refused_before_launch() {
    let t = Scratch::new("mb-path").unwrap();
    let dir = t.0.join("tool:dir");
    fs::create_dir(&dir).unwrap();
    let mut p = release_profile();
    p.roots.push(dir.clone());
    p.path.push(dir);
    let r = run(&p, &seed(), None, &[]).unwrap_err();
    assert_eq!(reason(&r), ("E_CC_FAILED", "isolation_unavailable", ""));
    assert!(r.failure.message.contains("invalid PATH entry"), "{:?}", r.failure);
}

#[test]
fn failed_symbol_qualification_publishes_nothing() {
    let Some(p) = profile() else { return };
    let t = Scratch::new("mb-nm").unwrap();
    let tools = t.0.join("tools");
    fs::create_dir(&tools).unwrap();
    symlink("/usr/bin/objdump", tools.join("objdump")).unwrap();
    script(&tools, "nm", "echo 'nm: unsupported object' >&2; exit 1");
    // Keep the system toolchain closure, including symlink-target roots such as
    // /etc/alternatives; only the tool search path and the extra tools mount change.
    let mut roots = p.roots.clone();
    roots.push(tools.clone());
    let p = Profile { path: vec![tools.clone(), PathBuf::from("/usr/bin")], roots,
        links: p.links.clone(), ..p };
    let dest = t.0.join("out.zornbundle");
    let r = run(&p, &seed(), Some(&dest), &[]).unwrap_err();
    assert_eq!(r.failure.code, "E_CC_FAILED", "{:?}", r.failure);
    assert_eq!(r.failure.details["tool"], "nm", "{:?}", r.failure);
    nothing_published(&dest);
}

// ---------------------------------------------------------------------------------------------
// Private wire 3 jobs through the same sandbox.

mod wire3 {
    use std::fs::{self, File};
    use std::os::unix::fs::FileExt;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use zorn_cli::managed_build::{JobInput, Limits, Profile, Rejected, WIRE3_MIN_REPLY, probe_wire3, run_wire3, run_wire3_cached};
    use zorn_cli::managed_transfer::Artifact;
    use zorn_cli::managed_wire::{Hash, SOURCE_LIMIT};
    use zorn_cli::pipeline::Scratch;
    use zorn_cli::reuse_store::Store;

    use super::{MIGRATE, SEED, cache_entries, profile, reason, script, slow_cache_reader, standalone, survivors, template};

    fn text(dir: &Path, name: &str, text: &str) -> (File, Artifact) {
        let path = dir.join(name);
        fs::write(&path, text).unwrap();
        let file = File::open(path).unwrap();
        let artifact = Artifact::of_file(&file).unwrap();
        (file, artifact)
    }

    fn hash(s: &str) -> Hash { s.parse().unwrap() }

    fn seed(p: &Profile, files: &Path, src: &str, native: Option<&Path>) -> Result<zorn_cli::managed_build::BuiltWire3, Rejected> {
        let (file, artifact) = text(files, "seed.zorn", src);
        run_wire3(p, JobInput::Seed { seed: (&file, &artifact) }, &[], native, &[])
    }

    fn patch(p: &Profile, files: &Path, base: &str, base_ir_hash: &str, src: &str, native: Option<&Path>)
        -> Result<zorn_cli::managed_build::BuiltWire3, Rejected>
    {
        let (bf, ba) = text(files, "base.zorn", base);
        let (pf, pa) = text(files, "patch.zorn", src);
        let h = hash(base_ir_hash);
        run_wire3(p, JobInput::Patch { base: (&bf, &ba), base_commit: 3, base_ir_hash: &h, patch: (&pf, &pa) }, &[], native, &[])
    }

    fn empty(dir: &Path) {
        let left: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert!(left.is_empty(), "{left:?}");
    }

    /// The release profile with the directory of the real worker readable in the sandbox, for
    /// wrapper scripts that run it differently.
    fn with_real_worker(p: &Profile) -> (Profile, PathBuf) {
        let real = PathBuf::from(env!("CARGO_BIN_EXE_zorn-build-worker"));
        let mut p = p.clone();
        p.roots.push(real.parent().unwrap().to_owned());
        (p, real)
    }

    #[test]
    fn wire3_cached_verification_build_and_refusals_match_cold() {
        let Some(p) = profile() else { return };
        let files = Scratch::new("w3b-cache").unwrap();
        let native = Scratch::new("w3b-cache-native").unwrap();
        let cache_dir = files.0.join("cache");
        let cache = Store::at(&cache_dir).unwrap();
        let (_, base) = standalone(SEED);
        let (sf, sa) = text(&files.0, "seed.zorn", SEED);
        let seed_input = JobInput::Seed { seed: (&sf, &sa) };
        let (bf, ba) = text(&files.0, "base.zorn", &base.source);
        let (pf, pa) = text(&files.0, "patch.zorn", &template(MIGRATE, &base));
        let h = hash(&base.ir_hash);
        let input = JobInput::Patch { base: (&bf, &ba), base_commit: 3, base_ir_hash: &h, patch: (&pf, &pa) };
        let cold = run_wire3_cached(&p, input, &[], None, &[], None).unwrap();
        run_wire3_cached(&p, seed_input, &[], None, &[], Some(&cache)).unwrap();
        assert!(!cache.load(&base.ir_hash).expect("successful seed must warm the cache")
            .certificates.expect("cached seed must have certificates").units.is_empty());
        let warm = run_wire3_cached(&p, input, &[], None, &[], Some(&cache)).unwrap();
        assert_eq!(cold.checked, warm.checked);
        let cold = run_wire3_cached(&p, input, &[], Some(&native.0), &[], None).unwrap();
        let warm = run_wire3_cached(&p, input, &[], Some(&native.0), &[], Some(&cache)).unwrap();
        let expected = cold.checked.clone();
        assert_eq!(cold.checked, warm.checked);
        for built in [cold, warm] {
            let (so, artifact) = built.native.unwrap();
            assert_eq!(Artifact::of_file(&so).unwrap(), artifact);
            let mut magic = [0; 4];
            so.read_exact_at(&mut magic, 0).unwrap();
            assert_eq!(&magic, b"\x7fELF");
        }
        empty(&native.0);
        let cap_source = SEED.replace("caps: [];", "caps: [log];");
        let (cap_file, cap_artifact) = text(&files.0, "cap.zorn", &cap_source);
        let cap_input = JobInput::Seed { seed: (&cap_file, &cap_artifact) };
        run_wire3_cached(&p, cap_input, &["log".into()], None, &[], Some(&cache)).unwrap();
        assert_eq!(run_wire3_cached(&p, cap_input, &[], None, &[], Some(&cache)).unwrap_err().failure.code, "E_CAP_NOT_GRANTED");
        let before = cache_entries(&cache_dir);
        let stale_hash = hash(&"0".repeat(64));
        let stale = JobInput::Patch { base: (&bf, &ba), base_commit: 3, base_ir_hash: &stale_hash, patch: (&pf, &pa) };
        assert_eq!(run_wire3_cached(&p, stale, &[], None, &[], Some(&cache)).unwrap_err().failure.code, "E_PATCH_STALE_BASE");
        let (bad_file, bad_artifact) = text(&files.0, "bad.zorn",
            &template(MIGRATE, &base).replace("multiplier: 2, ..old", "multiplier: false, ..old"));
        let bad = JobInput::Patch { base: (&bf, &ba), base_commit: 3, base_ir_hash: &h, patch: (&bad_file, &bad_artifact) };
        assert!(!run_wire3_cached(&p, bad, &[], None, &[], Some(&cache)).unwrap_err().diagnostics.is_empty());
        let mut limited = p.clone();
        limited.limits.scratch = 64 << 10;
        assert!(run_wire3_cached(&limited, input, &[], Some(&native.0), &[], Some(&cache)).is_err());
        assert_eq!(cache_entries(&cache_dir), before);
        let pack = cache_entries(&cache_dir).into_iter()
            .find(|path| path.file_name().unwrap().to_string_lossy().starts_with(&base.ir_hash)).unwrap();
        fs::write(pack, b"truncated").unwrap();
        let fallback = run_wire3_cached(&p, input, &[], None, &[], Some(&cache)).unwrap();
        assert_eq!(fallback.checked, expected);
        fs::remove_dir_all(cache_dir.join("verified-bases")).unwrap();
        fs::write(cache_dir.join("verified-bases"), b"not a directory").unwrap();
        let fallback = run_wire3_cached(&p, input, &[], None, &[], Some(&cache)).unwrap();
        assert_eq!(fallback.checked, expected);
        empty(&native.0);
    }

    #[test]
    #[ignore = "two system C compilers and the release build sandbox required"]
    fn wire3_native_fragments_match_cold_for_both_compilers() {
        let Some(mut p) = profile() else { return };
        p.limits.wall = Duration::from_secs(60);
        let files = Scratch::new("w3b-native-fragments").unwrap();
        let native = Scratch::new("w3b-native-fragments-output").unwrap();
        let mut source = SEED.replace("s.count + s.step_size", "rule_0(s.count)");
        for i in 0..32 {
            source.push_str(&format!("\nfn rule_{i}(x: i64) -> i64 {{ return rule_{}(x); }}\n", i + 1));
        }
        source.push_str("\nfn rule_32(x: i64) -> i64 { return x + 1; }\n");
        let (_, base) = standalone(&source);
        let edit = format!("patch counter base #{} {{ fn rule_32(x: i64) -> i64 {{ return x + 2; }} }}", base.ir_hash);
        let (seed_file, seed_artifact) = text(&files.0, "native-seed.zorn", &source);
        let (base_file, base_artifact) = text(&files.0, "native-base.zorn", &base.source);
        let (patch_file, patch_artifact) = text(&files.0, "native-patch.zorn", &edit);
        let cross = format!("patch counter base #{} {{ \
            fn rule_31(x: i64) -> i64 {{ return rule_32(x, 3); }} \
            fn rule_32(x: i64, n: i64) -> i64 {{ return x + n; }} }}", base.ir_hash);
        let (cross_file, cross_artifact) = text(&files.0, "native-cross.zorn", &cross);
        let base_hash = hash(&base.ir_hash);
        let seed = JobInput::Seed { seed: (&seed_file, &seed_artifact) };
        let patch = JobInput::Patch { base: (&base_file, &base_artifact), base_commit: 1, base_ir_hash: &base_hash,
            patch: (&patch_file, &patch_artifact) };
        let cross = JobInput::Patch { base: (&base_file, &base_artifact), base_commit: 1, base_ir_hash: &base_hash,
            patch: (&cross_file, &cross_artifact) };
        for cc in ["gcc", "clang"] {
            p.cc = Path::new("/usr/bin").join(cc);
            let cache_dir = files.0.join(format!("{cc}-native-cache"));
            let cache = Store::at(&cache_dir).unwrap();
            run_wire3_cached(&p, seed, &[], Some(&native.0), &[], Some(&cache)).unwrap();
            assert!(zorn_codegen_c::native_cache::snapshot(&cache_dir, 8 << 20).is_some());
            let cold = run_wire3_cached(&p, patch, &[], Some(&native.0), &[], None).unwrap();
            let warm = run_wire3_cached(&p, patch, &[], Some(&native.0), &[], Some(&cache)).unwrap();
            assert_eq!(cold.checked, warm.checked);
            assert_eq!(cold.native.unwrap().1, warm.native.unwrap().1);
            let a = run_wire3_cached(&p, cross, &[], Some(&native.0), &[], None).unwrap();
            let b = run_wire3_cached(&p, cross, &[], Some(&native.0), &[], Some(&cache)).unwrap();
            assert_eq!(a.checked, b.checked);
            assert_eq!(a.native.unwrap().1, b.native.unwrap().1);
            for entry in fs::read_dir(cache_dir.join("native-fragments")).unwrap() {
                fs::write(entry.unwrap().path(), b"truncated").unwrap();
            }
            let fallback = run_wire3_cached(&p, patch, &[], Some(&native.0), &[], Some(&cache)).unwrap();
            assert_eq!(fallback.checked, cold.checked);
            assert!(zorn_codegen_c::native_cache::snapshot(&cache_dir, 8 << 20).is_some());
            let native_cache = cache_dir.join("native-fragments");
            fs::remove_dir_all(&native_cache).unwrap();
            fs::write(&native_cache, b"not a directory").unwrap();
            let unusable = run_wire3_cached(&p, patch, &[], Some(&native.0), &[], Some(&cache)).unwrap();
            assert_eq!(unusable.checked, cold.checked);
        }
        empty(&native.0);
    }

    #[test]
    fn slow_cache_validation_falls_back_within_the_wire3_job_deadline() {
        let Some(p) = profile() else { return };
        let files = Scratch::new("w3b-cache-deadline").unwrap();
        let cache_dir = files.0.join("cache");
        let cache = Store::at(&cache_dir).unwrap();
        let (_, base) = standalone(SEED);
        let (sf, sa) = text(&files.0, "seed.zorn", SEED);
        run_wire3_cached(&p, JobInput::Seed { seed: (&sf, &sa) }, &[], None, &[], Some(&cache)).unwrap();
        let (bf, ba) = text(&files.0, "base.zorn", &base.source);
        let (pf, pa) = text(&files.0, "patch.zorn", &template(MIGRATE, &base));
        let h = hash(&base.ir_hash);
        let input = JobInput::Patch { base: (&bf, &ba), base_commit: 3, base_ir_hash: &h, patch: (&pf, &pa) };
        let expected = run_wire3_cached(&p, input, &[], None, &[], None).unwrap();
        let slow = slow_cache_reader(&p, &files.0);
        let start = Instant::now();
        let actual = run_wire3_cached(&slow, input, &[], None, &[], Some(&cache)).unwrap();
        assert!(files.0.join("cache-read-started").exists());
        assert!(start.elapsed() < slow.limits.wall + Duration::from_secs(1));
        assert_eq!(actual.checked, expected.checked);
    }

    #[test]
    fn wire3_seed_and_migration_verify_and_build() {
        let Some(p) = profile() else { return };
        assert_eq!(p.limits, Limits::default());
        probe_wire3(&p, &[]).unwrap();
        let files = Scratch::new("w3b-files").unwrap();
        let native = Scratch::new("w3b-native").unwrap();
        let (ir, base) = standalone(SEED);

        let verified = seed(&p, &files.0, SEED, None).unwrap();
        assert!(verified.native.is_none());
        let c = &verified.checked;
        assert_eq!((c.cell.as_str(), c.ir_hash.as_str(), c.state_type_hash.as_str()),
            ("counter", base.ir_hash.as_str(), base.manifest.state_type_hash.as_str()));
        assert!(c.added_caps.is_empty());
        assert_eq!(c.diagnostics[0]["code"], "W_UNUSED_PARAM");

        let built = seed(&p, &files.0, SEED, Some(&native.0)).unwrap();
        assert_eq!(built.checked, verified.checked);
        let (so, artifact) = built.native.unwrap();
        assert_eq!(Artifact::of_file(&so).unwrap(), artifact);
        let mut magic = [0u8; 4];
        so.read_exact_at(&mut magic, 0).unwrap();
        assert_eq!(&magic, b"\x7fELF");
        empty(&native.0);

        let text = template(MIGRATE, &base);
        let (ast, _) = zorn_syntax::parse_program(text.as_bytes(), "<patch>");
        let zorn_syntax::FileKind::Patch(decl) = ast.unwrap().kind else { unreachable!() };
        let expected = zorn_check::verify_patch(&ir, &[], &[], &decl, zorn_check::Platform::base(), &Default::default()).merged.unwrap();
        let verified = patch(&p, &files.0, &base.source, &base.ir_hash, &text, None).unwrap();
        assert_eq!(verified.checked.ir_hash.as_str(), expected.ir_hash);
        assert_eq!(verified.checked.state_type_hash.as_str(), expected.manifest.state_type_hash);
        assert_ne!(expected.manifest.state_type_hash, base.manifest.state_type_hash, "the fixture migrates");
        let built = patch(&p, &files.0, &base.source, &base.ir_hash, &text, Some(&native.0)).unwrap();
        assert_eq!(built.checked, verified.checked);
        let (so, artifact) = built.native.unwrap();
        assert_eq!(Artifact::of_file(&so).unwrap(), artifact);
        empty(&native.0);
    }

    #[test]
    fn wire3_has_no_one_mib_program_policy() {
        let Some(p) = profile() else { return };
        let files = Scratch::new("w3b-large").unwrap();
        let (_, base) = standalone(SEED);
        let large = base.source.replacen("/// ", &format!("/// {} ", "x".repeat(SOURCE_LIMIT)), 1);
        let (_, finalized) = standalone(&large);
        assert!(finalized.source.len() > SOURCE_LIMIT);
        let verified = seed(&p, &files.0, &large, None).unwrap();
        assert_eq!(verified.checked.ir_hash.as_str(), finalized.ir_hash);
    }

    #[test]
    fn wire3_refusals_keep_diagnostics_and_return_no_native() {
        let Some(mut p) = profile() else { return };
        let files = Scratch::new("w3b-reject").unwrap();
        let native = Scratch::new("w3b-reject-native").unwrap();
        let (_, base) = standalone(SEED);
        let bad = template(MIGRATE, &base).replace("multiplier: 2, ..old", "multiplier: false, ..old");
        let r = patch(&p, &files.0, &base.source, &base.ir_hash, &bad, Some(&native.0)).unwrap_err();
        assert_eq!(r.failure.exit, 1);
        assert!(!r.diagnostics.is_empty());
        assert_eq!(r.diagnostics[0]["code"], r.failure.code.as_str());
        assert!(r.failure.details.get("diagnostics").is_none());
        let diagnostics_bytes = serde_json::to_vec(&r.diagnostics).unwrap().len();
        let r = patch(&p, &files.0, &base.source, &"0".repeat(64), &template(MIGRATE, &base), Some(&native.0)).unwrap_err();
        assert_eq!((r.failure.code.as_str(), r.failure.exit), ("E_PATCH_STALE_BASE", 4));
        assert_eq!(r.failure.details["expected"], base.ir_hash);
        let r = seed(&p, &files.0, &SEED.replace("caps: [];", "caps: [log];"), Some(&native.0)).unwrap_err();
        assert_eq!((r.failure.code.as_str(), r.failure.exit), ("E_CAP_NOT_GRANTED", 4));
        empty(&native.0);

        // Over-budget diagnostics: the worker's reply ceiling is the profile's.
        p.limits.reply = diagnostics_bytes / 2;
        let r = patch(&p, &files.0, &base.source, &base.ir_hash, &bad, None).unwrap_err();
        assert_eq!(reason(&r), ("E_CC_FAILED", "build_limit", "reply"), "{:?}", r.failure);
        // A build job needs room for one full download chunk per reply.
        p.limits.reply = WIRE3_MIN_REPLY - 1;
        let r = seed(&p, &files.0, SEED, Some(&native.0)).unwrap_err();
        assert_eq!(reason(&r).1, "isolation_unavailable", "{:?}", r.failure);
        empty(&native.0);
    }

    #[test]
    fn wire3_scratch_ceiling_fails_the_build() {
        let Some(mut p) = profile() else { return };
        let files = Scratch::new("w3b-scratch").unwrap();
        let native = Scratch::new("w3b-scratch-native").unwrap();
        p.limits.scratch = 64 << 10;
        let r = seed(&p, &files.0, SEED, Some(&native.0)).unwrap_err();
        assert_eq!(reason(&r), ("E_CC_FAILED", "build_limit", "scratch"), "{:?}", r.failure);
        empty(&native.0);
        seed(&p, &files.0, SEED, None).unwrap();
        // Inputs that cannot fit the scratch filesystem never start a job.
        let r = seed(&p, &files.0, &format!("{SEED}{}", " ".repeat(64 << 10)), None).unwrap_err();
        assert_eq!(reason(&r), ("E_CC_FAILED", "build_limit", "scratch"), "{:?}", r.failure);
    }

    const NEGOTIATED: &str = r#"read -r line; printf '%s\n' '{"v":2,"id":"n","ok":true,"result":{"version":3}}'"#;

    #[test]
    fn wire3_wall_deadline_kills_and_reaps_the_whole_job() {
        let Some(mut p) = profile() else { return };
        let t = Scratch::new("w3b-wall").unwrap();
        let native = Scratch::new("w3b-wall-native").unwrap();
        let marker = format!("zorn-w3wall-{}", std::process::id());
        p.worker = script(&t.0, "probe", &format!("{NEGOTIATED}\n(exec -a {marker} sleep 1000) & setsid bash -c 'exec -a {marker} sleep 1000' & exec -a {marker} sleep 1000"));
        p.limits.wall = Duration::from_millis(1500);
        let start = Instant::now();
        let r = seed(&p, &t.0, SEED, Some(&native.0)).unwrap_err();
        assert_eq!(reason(&r), ("E_CC_FAILED", "build_limit", "wall"), "{:?}", r.failure);
        assert!(start.elapsed() < Duration::from_secs(5));
        empty(&native.0);
        let deadline = Instant::now() + Duration::from_secs(2);
        while !survivors(&marker).is_empty() && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(20)); }
        assert_eq!(survivors(&marker), Vec::<String>::new());
    }

    #[test]
    fn wire3_worker_eof_or_foreign_ids_abort_the_job() {
        let Some(p) = profile() else { return };
        let t = Scratch::new("w3b-eof").unwrap();
        let native = Scratch::new("w3b-eof-native").unwrap();
        let unavailable = |p: &Profile, why: &str| {
            let r = seed(p, &t.0, SEED, Some(&native.0)).unwrap_err();
            assert_eq!(reason(&r).1, "isolation_unavailable", "{:?}", r.failure);
            assert!(r.failure.message.contains(why), "{:?}", r.failure);
            empty(&native.0);
        };
        let opened = |result: &str| format!(
            "{NEGOTIATED}\nread -r line; printf '%s\\n' '{{\"v\":3,\"id\":\"r1\",\"ok\":true,\"result\":{result}}}'\nread -r line; exit 0");
        // EOF in the middle of the input upload.
        unavailable(&Profile { worker: script(&t.0, "eof", &opened(r#"{"seed":"0123456789abcdef0123456789abcdef"}"#)), ..p.clone() },
            "before its output was collected");
        // Upload IDs for roles this job did not supply.
        unavailable(&Profile { worker: script(&t.0, "foreign", &opened(
            r#"{"seed":"0123456789abcdef0123456789abcdef","patch":"0123456789abcdef0123456789abcdee"}"#)), ..p.clone() },
            "do not belong to this job");
        // EOF in the middle of the native download: the real worker behind a truncating pipe.
        let (q, real) = with_real_worker(&p);
        // Relay whole reply lines until the first large one, a download chunk: forward part of it,
        // then kill the worker (`$$` is the shell that exec'd it).
        let relay = r#"while IFS= read -r line; do if [ ${#line} -gt 4096 ]; then printf '%s' "${line:0:100}"; kill -KILL $$; exit 0; fi; printf '%s\n' "$line"; done"#;
        let worker = script(&t.0, "truncate", &format!("exec {} \"$@\" > >({relay})", real.display()));
        unavailable(&Profile { worker, ..q }, "before its output was collected");
    }

    #[test]
    fn a_worker_without_wire3_fails_negotiation_without_downgrade() {
        let Some(p) = profile() else { return };
        let t = Scratch::new("w3b-legacy").unwrap();
        let native = Scratch::new("w3b-legacy-native").unwrap();
        let (mut q, real) = with_real_worker(&p);
        // The legacy one-shot worker reads one whole-text job through EOF and never answers.
        q.worker = script(&t.0, "legacy", &format!("exec {}", real.display()));
        q.limits.wall = Duration::from_millis(1500);
        let r = seed(&q, &t.0, SEED, Some(&native.0)).unwrap_err();
        assert_eq!(reason(&r).1, "isolation_unavailable", "{:?}", r.failure);
        let r = probe_wire3(&q, &[]).unwrap_err();
        assert_eq!(reason(&r).1, "isolation_unavailable", "{:?}", r.failure);
        // A peer that answers with something else than a wire 3 selection.
        q.worker = script(&t.0, "garbage", r#"read -r line; printf '%s\n' '{"ok":false,"diagnostics":[]}'"#);
        let r = probe_wire3(&q, &[]).unwrap_err();
        assert_eq!(reason(&r).1, "isolation_unavailable", "{:?}", r.failure);
        q.worker = script(&t.0, "refuse", r#"read -r line; printf '%s\n' '{"v":2,"id":"n","ok":false,"error":{"code":"E_PROTOCOL_VERSION","message":"no","details":{"supported":[2]}}}'"#);
        let r = seed(&q, &t.0, SEED, None).unwrap_err();
        assert_eq!(reason(&r).1, "isolation_unavailable", "{:?}", r.failure);
        empty(&native.0);
    }
}
