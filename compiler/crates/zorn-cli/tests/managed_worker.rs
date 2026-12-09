use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::{Command, Stdio};

use zorn_cli::managed_wire::SOURCE_LIMIT;
use zorn_cli::output::Ctx;
use zorn_cli::pipeline::{self, Scratch};
use zorn_syntax::FileKind;
use serde_json::{Value, json};

const SEED: &str = include_str!("fixtures/counter.zorn");
const CLEAN: &str = include_str!("fixtures/patch_step3.zorn");
const MIGRATE: &str = include_str!("fixtures/patch_v2.zorn");
const REPAIR: &str = "patch counter base #{{ir_hash}} { migrate CounterState#{{type_hash:CounterState}} -> CounterState (old) { return CounterState { count: 7, ..old }; } }";

fn job(dir: &Path, request: Value, env: &[(&str, &str)]) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_zorn-build-worker")).current_dir(dir)
        .envs(env.iter().copied()).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    serde_json::to_writer(child.stdin.as_mut().unwrap(), &request).unwrap();
    drop(child.stdin.take());
    let out = child.wait_with_output().unwrap();
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.success(), reply["ok"].as_bool().unwrap(), "{reply}");
    assert_eq!(dir.join("candidate.zornbundle").exists(), out.status.success() && request["build"] == true, "{reply}");
    assert!(!dir.join("candidate.tmp").exists());
    reply
}

fn seed(src: &str, build: bool) -> Value { json!({"kind":"seed", "granted":[], "source":src, "build":build}) }
fn patch(base: &str, hash: &str, src: &str, build: bool) -> Value {
    json!({"kind":"patch", "base_source":base, "base_ir_hash":hash, "granted":[], "source":src, "build":build})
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
fn forbid_cc(dir: &Path) -> &str {
    let path = dir.join("cc-probe");
    fs::write(&path, "#!/bin/sh\ntouch cc-called\nexit 1\n").unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    "./cc-probe"
}

#[test]
fn seed_and_patch_artifacts_match_standalone_verification() {
    let (ir, base) = standalone(SEED);
    for input in [None, Some(CLEAN), Some(MIGRATE), Some(REPAIR)] {
        let t = Scratch::new("worker-bundle").unwrap();
        let (mut req, wanted) = if let Some(text) = input {
            let text = template(text, &base);
            let (ast, _) = zorn_syntax::parse_program(text.as_bytes(), "<patch>");
            let FileKind::Patch(decl) = ast.unwrap().kind else { unreachable!() };
            let checked = zorn_check::verify_patch(&ir, &[], &[], &decl, zorn_check::Platform::base(), &Default::default());
            (patch(&base.source, &base.ir_hash, &text, false), checked.merged.unwrap().ir_hash)
        } else { (seed(SEED, false), base.ir_hash.clone()) };
        let r = job(&t.0, req.clone(), &[("CC", forbid_cc(&t.0))]);
        assert_eq!(r["result"]["ir_hash"], wanted, "{r}");
        assert_eq!(r["result"]["added_caps"], json!([]));
        assert!(!t.0.join("cc-called").exists());
        req["build"] = true.into();
        let built = job(&t.0, req, &[]);
        assert_eq!(built, r);
        let dir = t.0.join("candidate.zornbundle");
        let m: Value = serde_json::from_slice(&fs::read(dir.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(m["ir_hash"], wanted);
        if input.is_some() { assert_eq!(m["base_ir_hash"], base.ir_hash); }
        if input == Some(REPAIR) { assert_eq!(wanted, base.ir_hash); }
        assert!(dir.join(m["binary"].as_str().unwrap()).is_file());
    }
}

#[test]
fn grants_are_facts_not_authority_and_invalid_patches_keep_diagnostics() {
    let t = Scratch::new("worker-grants").unwrap();
    let (ir, base) = standalone(SEED);
    let caps = "patch counter base #{{ir_hash}} { caps: [log, clock]; }";
    let text = template(caps, &base);
    let mut req = patch(SEED, &base.ir_hash, &text, false);
    let env = [("CC", forbid_cc(&t.0))];
    assert_eq!(job(&t.0, req.clone(), &env)["result"]["added_caps"], json!(["clock", "log"]));
    req["granted"] = json!(["clock"]);
    assert_eq!(job(&t.0, req, &env)["result"]["added_caps"], json!(["log"]));
    for text in [caps.replace("{{ir_hash}}", "00000000"), MIGRATE.replace("{{type_hash:CounterState}}", "00000000"),
        caps.replace("; }", "; extern \"C\" fn unknown() -> i64; }"),
        MIGRATE.replace("invariant: state.step_size", "caps: [log]; invariant: state.step_size").replace("multiplier: 2, ..old", "multiplier: false, ..old")] {
        let src = template(&text, &base);
        let (ast, _) = zorn_syntax::parse_program(src.as_bytes(), "<patch>");
        let FileKind::Patch(p) = ast.unwrap().kind else { unreachable!() };
        let expected = zorn_check::verify_patch(&ir, &[], &["clock".into(), "log".into()], &p, zorn_check::Platform::base(), &Default::default());
        let r = job(&t.0, patch(SEED, &base.ir_hash, &src, true), &env);
        assert_eq!(r["ok"], false, "{r}");
        assert_eq!(r["diagnostics"], json!(expected.diagnostics));
    }
    let bad = job(&t.0, patch(SEED, &"0".repeat(64), &text, true), &env);
    assert_eq!(bad["error"]["code"], "E_PATCH_STALE_BASE");
    let bad = job(&t.0, seed(&SEED.replace("caps: [];", "caps: [log];"), true), &env);
    assert_eq!(bad["error"]["code"], "E_CAP_NOT_GRANTED");
    assert_eq!(job(&t.0, seed("struct", true), &env)["ok"], false);
    let mut native = seed(include_str!("../../../../examples/native-math/main.zorn"), true);
    native["granted"] = json!(["native", "stdout"]);
    let denied = job(&t.0, native, &env);
    assert!(denied["diagnostics"].as_array().unwrap().iter().any(|d| d["code"] == "E_EXTERN_UNKNOWN"), "{denied}");
    let mut paths = seed(SEED, true);
    paths["output"] = json!("client.zornbundle");
    assert_eq!(job(&t.0, paths, &env)["error"]["code"], "E_BAD_REQUEST");
    assert!(!t.0.join("cc-called").exists());
}

#[test]
fn canonical_size_gate_precedes_native_build_for_seed_and_merge() {
    let t = Scratch::new("worker-limit").unwrap();
    let (_, base) = standalone(SEED);
    let exact = base.source.replacen("Persistent", &"x".repeat(SOURCE_LIMIT - base.source.len() + "Persistent".len()), 1);
    let env = [("CC", forbid_cc(&t.0))];
    let padded = format!("{}{}", SEED, " ".repeat(SOURCE_LIMIT));
    let r = job(&t.0, seed(&padded, false), &env);
    assert_eq!(r["result"]["ir_hash"], base.ir_hash, "{r}");
    let r = job(&t.0, seed(&exact, false), &env);
    assert_eq!(r["ok"], true, "{r}");
    let hash = r["result"]["ir_hash"].as_str().unwrap();
    let longer = exact.replacen("/// ", "/// x", 1);
    let grow = format!("patch counter base #{hash} {{ fn extra() -> i64 {{ return 1; }} }}");
    for req in [seed(&longer, true), patch(&exact, hash, &grow, true)] {
        let r = job(&t.0, req, &env);
        assert_eq!(r["error"]["code"], "E_BAD_REQUEST", "{r}");
        assert_eq!(r["error"]["details"]["reason"], "source_limit");
    }
    assert!(!t.0.join("cc-called").exists());
}

#[test]
fn missing_symbol_qualification_never_publishes() {
    let t = Scratch::new("worker-no-nm").unwrap();
    let path = std::env::var_os("PATH").unwrap();
    for tool in ["gcc", "as", "ld", "objdump"] {
        let src = std::env::split_paths(&path).map(|p| p.join(tool)).find(|p| p.is_file()).unwrap();
        symlink(src, t.0.join(tool)).unwrap();
    }
    let r = job(&t.0, seed(SEED, true), &[("CC", "gcc"), ("PATH", t.0.to_str().unwrap())]);
    assert_eq!(r["error"]["code"], "E_CC_FAILED", "{r}");
    assert_eq!(r["error"]["details"]["tool"], "nm");
}

// ---------------------------------------------------------------------------------------------
// Private wire 3 jobs (`zorn-build-worker --wire3`), driven directly without a sandbox.

mod wire3 {
    use std::fs::{self, File};
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::fs::FileExt;
    use std::path::{Path, PathBuf};
    use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

    use zorn_cli::managed_transfer::{Artifact, Call, Chunk, Client, Kind, digest, receive_file, send_file};
    use zorn_cli::managed_wire::RpcError;
    use zorn_cli::pipeline::Scratch;
    use serde_json::{Value, json};

    use super::{CLEAN, MIGRATE, SEED, SOURCE_LIMIT, forbid_cc, standalone, template};

    struct Pipe {
        stdin: ChildStdin,
        stdout: ChildStdout,
    }

    impl Read for Pipe {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> { self.stdout.read(buf) }
    }

    impl Write for Pipe {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> { self.stdin.write(buf) }
        fn flush(&mut self) -> std::io::Result<()> { self.stdin.flush() }
    }

    struct Worker {
        child: Child,
        client: Client<Pipe>,
        dir: PathBuf,
    }

    fn spawn(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> (Child, Pipe) {
        let mut child = Command::new(env!("CARGO_BIN_EXE_zorn-build-worker")).arg("--wire3").args(args)
            .current_dir(dir).envs(env.iter().copied()).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let pipe = Pipe { stdin: child.stdin.take().unwrap(), stdout: child.stdout.take().unwrap() };
        (child, pipe)
    }

    impl Worker {
        fn start(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Worker {
            let (child, pipe) = spawn(dir, args, env);
            let client = Client::negotiate(pipe, 8 << 20).unwrap_or_else(|e| panic!("{e}"));
            Worker { child, client, dir: dir.to_owned() }
        }

        fn call(&mut self, method: &str, params: Value) -> Result<Value, RpcError> {
            self.client.call_value(method, params).unwrap()
        }

        fn err(&mut self, method: &str, params: Value) -> RpcError {
            self.call(method, params).expect_err(method)
        }

        /// EOF ends the worker; nothing of the job stays in its directory.
        fn end(mut self) {
            self.client.close();
            assert!(self.child.wait().unwrap().success());
            let left: Vec<_> = fs::read_dir(&self.dir).unwrap().map(|e| e.unwrap().file_name()).collect();
            assert!(left.iter().all(|n| n == "cc-probe"), "{left:?}");
        }
    }

    fn text(dir: &Path, name: &str, text: &str) -> (File, Artifact) {
        let path = dir.join(name);
        fs::write(&path, text).unwrap();
        let file = File::open(path).unwrap();
        let artifact = Artifact::of_file(&file).unwrap();
        (file, artifact)
    }

    fn id(v: &Value) -> Value { json!({"transfer_id": v}) }

    fn reason(e: &RpcError) -> (&str, &str) {
        (e.code.as_str(), e.details.get("reason").and_then(Value::as_str).unwrap_or(""))
    }

    /// Open a seed job and upload it; returns the seed's upload ID.
    fn seed_job(w: &mut Worker, files: &Path, src: &str, build: bool) -> Value {
        let (file, artifact) = text(files, "seed.zorn", src);
        let opened = w.call("job_open", json!({"kind":"seed", "seed":artifact, "granted":[], "build":build})).unwrap();
        assert_eq!(opened.as_object().unwrap().keys().collect::<Vec<_>>(), ["seed"], "{opened}");
        send_file(&mut w.client, &serde_json::from_value(opened["seed"].clone()).unwrap(), &file, &artifact).unwrap();
        opened["seed"].clone()
    }

    fn patch_job(w: &mut Worker, files: &Path, base: &str, hash: &str, src: &str, build: bool) -> Value {
        let (bf, ba) = text(files, "base.zorn", base);
        let (pf, pa) = text(files, "patch.zorn", src);
        let opened = w.call("job_open", json!({"kind":"patch", "base":ba, "base_commit":7, "base_ir_hash":hash,
            "patch":pa, "granted":[], "build":build})).unwrap();
        let mut keys: Vec<_> = opened.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(keys, ["base", "patch"]);
        assert_ne!(opened["base"], opened["patch"]);
        for (role, file, artifact) in [("base", &bf, &ba), ("patch", &pf, &pa)] {
            send_file(&mut w.client, &serde_json::from_value(opened[role].clone()).unwrap(), file, artifact).unwrap();
        }
        opened
    }

    /// The legacy worker's bundle binary digest for the same job, for comparison.
    fn legacy_binary(request: Value) -> String {
        let t = Scratch::new("w3-legacy").unwrap();
        let r = super::job(&t.0, request, &[]);
        assert_eq!(r["ok"], true, "{r}");
        let dir = t.0.join("candidate.zornbundle");
        let m: Value = serde_json::from_slice(&fs::read(dir.join("manifest.json")).unwrap()).unwrap();
        digest(&fs::read(dir.join(m["binary"].as_str().unwrap())).unwrap()).to_string()
    }

    fn download(w: &mut Worker, files: &Path, native: &Value) -> (File, Artifact) {
        let artifact: Artifact = serde_json::from_value(native["artifact"].clone()).unwrap();
        let file = fs::OpenOptions::new().read(true).write(true).create_new(true).open(files.join("native.so")).unwrap();
        receive_file(&mut w.client, &serde_json::from_value(native["transfer_id"].clone()).unwrap(), &artifact, Kind::Binary, &file)
            .unwrap();
        let mut magic = [0u8; 4];
        file.read_exact_at(&mut magic, 0).unwrap();
        assert_eq!(&magic, b"\x7fELF");
        assert_eq!(w.call("transfer_close", id(&native["transfer_id"])).unwrap(), json!({}));
        (file, artifact)
    }

    #[test]
    fn seed_and_patches_verify_and_build_with_native_download() {
        let (ir, base) = standalone(SEED);
        for input in [None, Some(CLEAN), Some(MIGRATE)] {
            let t = Scratch::new("w3-job").unwrap();
            let files = Scratch::new("w3-files").unwrap();
            let src = input.map(|text| template(text, &base));
            let wanted = match &src {
                Some(src) => {
                    let (ast, _) = zorn_syntax::parse_program(src.as_bytes(), "<patch>");
                    let zorn_syntax::FileKind::Patch(decl) = ast.unwrap().kind else { unreachable!() };
                    let merged = zorn_check::verify_patch(&ir, &[], &[], &decl, zorn_check::Platform::base(), &Default::default())
                        .merged.unwrap();
                    (merged.ir_hash, merged.manifest.state_type_hash)
                }
                None => (base.ir_hash.clone(), base.manifest.state_type_hash.clone()),
            };
            let run = |build: bool, env: &[(&str, &str)]| {
                let mut w = Worker::start(&t.0, &[], env);
                match &src {
                    Some(src) => { patch_job(&mut w, &files.0, &base.source, &base.ir_hash, src, build); }
                    None => { seed_job(&mut w, &files.0, SEED, build); }
                }
                let r = w.call("job_finish", json!({})).unwrap();
                (w, r)
            };
            let probe = forbid_cc(&t.0).to_owned();
            let (w, verified) = run(false, &[("CC", &probe)]);
            w.end();
            assert!(!t.0.join("cc-called").exists());
            let legacy = match &src {
                Some(src) => super::patch(&base.source, &base.ir_hash, src, false),
                None => super::seed(SEED, false),
            };
            let legacy = super::job(&t.0, legacy, &[("CC", &probe)]);
            assert_eq!(verified, json!({"cell":"counter", "ir_hash":wanted.0,
                "state_type_hash":wanted.1, "added_caps":[], "diagnostics":legacy["diagnostics"]}));
            let (mut w, built) = run(true, &[]);
            let mut facts = built.clone();
            let native = facts.as_object_mut().unwrap().remove("native").unwrap();
            assert_eq!(facts, verified);
            let (_, artifact) = download(&mut w, &files.0, &native);
            // The pinned binary is gone after close.
            assert_eq!(reason(&w.err("get_chunk", json!({"transfer_id":native["transfer_id"], "offset":0, "length":1}))),
                ("E_TRANSFER_STATE", "unknown_transfer"));
            w.end();
            let legacy = match &src {
                Some(src) => super::patch(&base.source, &base.ir_hash, src, true),
                None => super::seed(SEED, true),
            };
            assert_eq!(artifact.sha256.to_string(), legacy_binary(legacy), "same qualified binary as the legacy job");
            if input == Some(MIGRATE) { assert_ne!(wanted.1, base.manifest.state_type_hash); }
        }
    }

    #[test]
    fn programs_beyond_the_legacy_one_mib_policy_verify_and_build() {
        let t = Scratch::new("w3-large").unwrap();
        let files = Scratch::new("w3-large-files").unwrap();
        let (_, base) = standalone(SEED);
        // Retained documentation trivia makes the canonical program itself larger than 1 MiB.
        let large = base.source.replacen("/// ", &format!("/// {} ", "x".repeat(SOURCE_LIMIT)), 1);
        let (_, finalized) = standalone(&large);
        assert!(finalized.source.len() > SOURCE_LIMIT);
        let mut w = Worker::start(&t.0, &[], &[]);
        seed_job(&mut w, &files.0, &large, true);
        let r = w.call("job_finish", json!({})).unwrap();
        assert_eq!(r["ir_hash"], finalized.ir_hash, "{r}");
        download(&mut w, &files.0, &r["native"]);
        w.end();

        let grow = format!("patch counter base #{} {{ fn extra() -> i64 {{ return 1; }} }}", finalized.ir_hash);
        let mut w = Worker::start(&t.0, &[], &[("CC", forbid_cc(&t.0))]);
        patch_job(&mut w, &files.0, &large, &finalized.ir_hash, &grow, false);
        let r = w.call("job_finish", json!({})).unwrap();
        assert_eq!(r["added_caps"], json!([]), "{r}");
        w.end();
    }

    /// Write raw lines, close stdin and collect every reply line.
    fn raw(dir: &Path, lines: &[String]) -> Vec<Value> {
        let (mut child, mut pipe) = spawn(dir, &[], &[]);
        for line in lines {
            let _ = pipe.stdin.write_all(line.as_bytes()).and_then(|_| pipe.stdin.write_all(b"\n"));
        }
        drop(pipe.stdin);
        let replies = BufReader::new(pipe.stdout).lines().map(|l| serde_json::from_str(&l.unwrap()).unwrap()).collect();
        assert!(child.wait().unwrap().success());
        replies
    }

    const NEGOTIATE: &str = r#"{"v":2,"id":"n","method":"negotiate","params":{"versions":[3]}}"#;

    #[test]
    fn negotiation_selects_only_wire_3_and_closes_on_other_versions() {
        let t = Scratch::new("w3-negotiate").unwrap();
        let refuse = raw(&t.0, &[r#"{"v":2,"id":"n","method":"negotiate","params":{"versions":[2]}}"#.into(), NEGOTIATE.into()]);
        assert_eq!(refuse.len(), 1, "closed after the refusal: {refuse:?}");
        assert_eq!(refuse[0]["error"]["code"], "E_PROTOCOL_VERSION");
        assert_eq!(refuse[0]["error"]["details"]["supported"], json!([3]));
        let early = raw(&t.0, &[r#"{"v":3,"id":"a","method":"job_finish","params":{}}"#.into()]);
        assert_eq!(early[0]["error"]["code"], "E_PROTOCOL_VERSION");
        for v in [1, 2] {
            let r = raw(&t.0, &[NEGOTIATE.into(), format!(r#"{{"v":{v},"id":"a","method":"job_finish","params":{{}}}}"#),
                r#"{"v":3,"id":"b","method":"job_finish","params":{}}"#.into()]);
            assert_eq!(r.len(), 2, "{r:?}");
            assert_eq!(r[0]["result"], json!({"version":3}));
            assert_eq!(r[1]["error"]["code"], "E_PROTOCOL_VERSION", "{r:?}");
            assert_eq!(r[1]["error"]["details"]["supported"], json!([3]));
        }
        let renegotiate = raw(&t.0, &[NEGOTIATE.into(), r#"{"v":3,"id":"a","method":"negotiate","params":{"versions":[3]}}"#.into()]);
        assert_eq!(renegotiate[1]["error"]["code"], "E_PROTOCOL_VERSION");
        assert_eq!(fs::read_dir(&t.0).unwrap().count(), 0);
    }

    #[test]
    fn job_and_transfer_state_errors() {
        let t = Scratch::new("w3-state").unwrap();
        let files = Scratch::new("w3-state-files").unwrap();
        let foreign = json!("0123456789abcdef0123456789abcdef");
        let mut w = Worker::start(&t.0, &[], &[]);
        assert_eq!(reason(&w.err("job_finish", json!({}))), ("E_BAD_REQUEST", "no_job"));
        assert_eq!(reason(&w.err("put_status", id(&foreign))), ("E_TRANSFER_STATE", "unknown_transfer"));
        assert_eq!(w.err("compile", json!({})).code, "E_UNKNOWN_METHOD");
        let (_, artifact) = text(&files.0, "seed.zorn", SEED);
        assert_eq!(reason(&w.err("job_open", json!({"kind":"seed", "seed":artifact, "granted":["log","clock"], "build":false}))),
            ("E_BAD_REQUEST", "invalid_params"));
        assert_eq!(reason(&w.err("job_open", json!({"kind":"seed", "seed":artifact, "granted":[], "build":false, "path":"x"}))),
            ("E_BAD_REQUEST", "invalid_params"));
        let opened = w.call("job_open", json!({"kind":"seed", "seed":artifact, "granted":[], "build":true})).unwrap();
        let seed = &opened["seed"];
        assert_eq!(reason(&w.err("job_open", json!({"kind":"seed", "seed":artifact, "granted":[], "build":true}))),
            ("E_BAD_REQUEST", "job_open"));
        let bytes = SEED.as_bytes();
        let put = |w: &mut Worker, chunk: Chunk| w.call("put_chunk", json!({"transfer_id":seed, "chunk":chunk}));
        let state = |r: Result<Value, RpcError>| {
            let e = r.unwrap_err();
            (reason(&e).0.to_owned(), reason(&e).1.to_owned(), e.details.get("next_offset").cloned())
        };
        assert_eq!(state(put(&mut w, Chunk::new(10, &bytes[10..20]))), ("E_TRANSFER_STATE".into(), "range".into(), Some(json!(0))));
        assert_eq!(put(&mut w, Chunk::new(0, &bytes[..10])).unwrap(), json!({"next_offset":10}));
        assert_eq!(put(&mut w, Chunk::new(0, &bytes[..10])).unwrap(), json!({"next_offset":10}));
        assert_eq!(state(put(&mut w, Chunk::new(0, b"xxxxxxxxxx"))), ("E_TRANSFER_STATE".into(), "conflict".into(), Some(json!(10))));
        let mut bad = Chunk::new(10, &bytes[10..]);
        bad.sha256 = digest(b"other");
        assert_eq!(state(put(&mut w, bad)), ("E_TRANSFER_INVALID".into(), "digest".into(), None));
        assert_eq!(state(w.call("put_chunk", json!({"transfer_id":foreign, "chunk":Chunk::new(10, &bytes[10..])}))).1, "unknown_transfer");
        assert_eq!(state(w.call("get_chunk", json!({"transfer_id":seed, "offset":0, "length":1}))).1, "wrong_direction");
        assert_eq!(state(w.call("get_chunk", json!({"transfer_id":foreign, "offset":0, "length":1}))).1, "unknown_transfer");
        assert_eq!(w.call("put_status", id(seed)).unwrap(), json!({"next_offset":10, "sealed":false}));
        assert_eq!(state(w.call("put_seal", id(seed))), ("E_TRANSFER_STATE".into(), "incomplete".into(), Some(json!(10))));
        assert_eq!(state(w.call("job_finish", json!({}))), ("E_TRANSFER_STATE".into(), "incomplete".into(), Some(json!(10))));
        assert_eq!(state(w.call("put_seal", id(&foreign))).1, "unknown_transfer");
        assert_eq!(put(&mut w, Chunk::new(10, &bytes[10..])).unwrap(), json!({"next_offset":bytes.len()}));
        assert_eq!(w.call("put_seal", id(seed)).unwrap(), json!({"artifact":artifact}));
        assert_eq!(state(put(&mut w, Chunk::new(0, &bytes[..10]))).1, "sealed");
        let built = w.call("job_finish", json!({})).unwrap();
        let native = &built["native"]["transfer_id"];
        assert_ne!(native, seed);
        assert_eq!(state(w.call("put_chunk", json!({"transfer_id":native, "chunk":Chunk::new(0, b"x")}))).1, "wrong_direction");
        assert_eq!(state(w.call("put_seal", id(native))).1, "wrong_direction");
        assert_eq!(state(w.call("get_chunk", json!({"transfer_id":native, "offset":0, "length":65537}))).1, "range");
        assert_eq!(reason(&w.err("job_finish", json!({}))), ("E_BAD_REQUEST", "job_finish"));
        // Closing is idempotent for any well-formed ID.
        assert_eq!(w.call("transfer_close", id(&foreign)).unwrap(), json!({}));
        assert_eq!(w.call("transfer_close", id(native)).unwrap(), json!({}));
        assert_eq!(w.call("transfer_close", id(native)).unwrap(), json!({}));
        w.end();

        // A whole-object failure at seal discards the upload; a closed input never finishes.
        let mut w = Worker::start(&t.0, &[], &[("CC", forbid_cc(&t.0))]);
        let mut lie = artifact.clone();
        lie.sha256 = digest(b"other");
        let opened = w.call("job_open", json!({"kind":"seed", "seed":lie, "granted":[], "build":false})).unwrap();
        let seed = &opened["seed"];
        for (offset, piece) in bytes.chunks(200).enumerate() {
            w.call("put_chunk", json!({"transfer_id":seed, "chunk":Chunk::new(offset as u64 * 200, piece)})).unwrap();
        }
        assert_eq!(reason(&w.err("put_seal", id(seed))), ("E_TRANSFER_INVALID", "digest"));
        assert_eq!(reason(&w.err("put_status", id(seed))), ("E_TRANSFER_STATE", "unknown_transfer"));
        assert_eq!(reason(&w.err("job_finish", json!({}))), ("E_TRANSFER_STATE", "incomplete"));
        w.end();
        assert!(!t.0.join("cc-called").exists());
    }

    #[test]
    fn stale_bases_compiler_errors_and_reply_budget() {
        let t = Scratch::new("w3-errors").unwrap();
        let files = Scratch::new("w3-errors-files").unwrap();
        let (ir, base) = standalone(SEED);
        let env = [("CC", forbid_cc(&t.0))];
        let migrate = template(MIGRATE, &base);

        let mut w = Worker::start(&t.0, &[], &env);
        patch_job(&mut w, &files.0, &base.source, &"0".repeat(64), &migrate, true);
        let e = w.err("job_finish", json!({}));
        assert_eq!(e.code, "E_PATCH_STALE_BASE");
        assert_eq!(e.details["expected"], base.ir_hash);
        assert_eq!(e.details["actual"], "0".repeat(64));
        w.end();

        // The patch's embedded base is checked against the compiled base.
        let mut w = Worker::start(&t.0, &[], &env);
        let embedded = MIGRATE.replace("{{ir_hash}}", "00000000").replace("{{type_hash:CounterState}}", &base.manifest.state_type_hash);
        patch_job(&mut w, &files.0, &base.source, &base.ir_hash, &embedded, true);
        let e = w.err("job_finish", json!({}));
        assert_eq!(e.code, "E_PATCH_STALE_BASE");
        assert_eq!(e.details["diagnostics"][0]["details"], json!({"expected":base.ir_hash, "actual":"00000000"}));
        w.end();

        let bad = migrate.replace("multiplier: 2, ..old", "multiplier: false, ..old");
        let (ast, _) = zorn_syntax::parse_program(bad.as_bytes(), "<patch>");
        let zorn_syntax::FileKind::Patch(decl) = ast.unwrap().kind else { unreachable!() };
        let expected = zorn_check::verify_patch(&ir, &[], &[], &decl, zorn_check::Platform::base(), &Default::default());
        let mut w = Worker::start(&t.0, &[], &env);
        patch_job(&mut w, &files.0, &base.source, &base.ir_hash, &bad, true);
        let e = w.err("job_finish", json!({}));
        assert_eq!(e.details["diagnostics"], json!(expected.diagnostics));
        assert_eq!(e.code, expected.diagnostics[0].code);
        w.end();

        let mut w = Worker::start(&t.0, &[], &env);
        seed_job(&mut w, &files.0, &SEED.replace("caps: [];", "caps: [log];"), true);
        assert_eq!(w.err("job_finish", json!({})).code, "E_CAP_NOT_GRANTED");
        w.end();

        // Diagnostics beyond the reply budget become a build limit, never a truncated reply.
        let limit = (serde_json::to_vec(&expected.diagnostics).unwrap().len() / 2).to_string();
        let mut w = Worker::start(&t.0, &[&limit], &env);
        patch_job(&mut w, &files.0, &base.source, &base.ir_hash, &bad, true);
        let e = w.err("job_finish", json!({}));
        assert_eq!(reason(&e), ("E_CC_FAILED", "build_limit"), "{e:?}");
        assert_eq!(e.details["limit"], "reply");
        w.end();
        assert!(!t.0.join("cc-called").exists());
    }
}
