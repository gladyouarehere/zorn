use std::io::{self, BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use zorn_cli::managed_wire::{REQUEST_LINE_LIMIT, SubmitParams};
use serde_json::{Value, json};

fn cli(args: &[&str], fd: Option<&UnixStream>, params: &str, dir: Option<&Path>, exit: i32) -> Value {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_zorn"));
    cmd.arg("--json").args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(dir) = dir { cmd.env("ZORN_RUNTIME_DIR", dir); }
    if let Some(stream) = fd {
        let fd = stream.as_raw_fd();
        cmd.args(["--fd", &fd.to_string()]);
        // Clear CLOEXEC in the child only, on the one explicitly delegated descriptor.
        unsafe { cmd.pre_exec(move || {
            if libc::fcntl(fd, libc::F_SETFD, 0) < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
        }); }
    }
    let mut child = cmd.spawn().unwrap();
    // A CLI that rejects its arguments may exit before it reads stdin; the
    // exit code and envelope below decide the test, so a closed pipe is fine.
    if let Err(e) = child.stdin.take().unwrap().write_all(params.as_bytes()) {
        assert_eq!(e.kind(), io::ErrorKind::BrokenPipe, "{e}");
    }
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(exit), "{} {}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["command"], args[0]);
    assert_eq!(v["ok"], exit == 0);
    assert!(v["diagnostics"].is_array());
    assert!(v.get(if exit == 0 { "error" } else { "result" }).is_none());
    v
}

fn pair() -> (UnixStream, BufReader<UnixStream>) {
    let (a, b) = UnixStream::pair().unwrap();
    for s in [&a, &b] { s.set_read_timeout(Some(Duration::from_secs(5))).unwrap(); }
    (a, BufReader::new(b))
}
fn read_req(server: &mut BufReader<UnixStream>, method: &str, params: &Value) -> Value {
    let mut line = String::new();
    server.read_line(&mut line).unwrap();
    let req: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(req["v"], 2);
    assert_eq!(req["method"], method);
    assert_eq!(&req["params"], params);
    req["id"].clone()
}
fn respond(server: &mut BufReader<UnixStream>, id: Value, mut reply: Value) {
    reply["v"] = json!(2);
    reply["id"] = id;
    for chunk in format!("{reply}\n").as_bytes().chunks(7) { server.get_mut().write_all(chunk).unwrap(); }
}
fn inspect(server: &mut BufReader<UnixStream>) {
    let id = read_req(server, "inspect", &json!({}));
    respond(server, id, json!({"ok":true,"result":{"cell":"meter","status":"ready"}}));
}
fn params() -> Value {
    json!({"base_commit":7,"base_ir_hash":"a".repeat(64),"source":"// Grüße\n", "nonce":"1".repeat(32)})
}
fn proposal() -> String {
    serde_json::from_value::<SubmitParams>(params()).unwrap().proposal_id("meter").to_string()
}
fn denied() -> Value {
    json!({"status":"denied","proposal_id":proposal(),"error":{"code":"E_CAP_NOT_GRANTED","message":"denied","details":{}}})
}

#[test]
fn sequential_commands_keep_the_delegated_stream_and_pending_is_not_committed() {
    let (client, mut server) = pair();
    let job = thread::spawn(move || {
        inspect(&mut server);
        let id = read_req(&mut server, "submit", &params());
        respond(&mut server, id, json!({"ok":true,"result":{"status":"pending","proposal_id":proposal()}}));
        let id = read_req(&mut server, "proposal", &json!({"proposal_id":proposal()}));
        respond(&mut server, id, json!({"ok":true,"result":denied()}));
    });
    let pending = cli(&["managed", "submit"], Some(&client), &params().to_string(), None, 0);
    assert_eq!(pending["result"], json!({"status":"pending","proposal_id":proposal()}));
    let known = cli(&["managed", "proposal"], Some(&client), &json!({"proposal_id":proposal()}).to_string(), None, 0);
    assert_eq!(known["result"], denied());
    job.join().unwrap();
}

#[test]
fn uncertain_submit_can_be_queried_without_resubmitting() {
    for corruption in ["EOF", "partial", "malformed", "wrong_id", "wrong_receipt", "wrong_error", "wrong_receipt_error"] {
        let (client, mut server) = pair();
        let (fresh, mut recovery) = pair();
        let job = thread::spawn(move || {
            inspect(&mut server);
            let id = read_req(&mut server, "submit", &params());
            match corruption {
                "EOF" => (),
                "partial" => server.get_mut().write_all(b"{\"ok\":true").unwrap(),
                "malformed" => server.get_mut().write_all(b"bad\n").unwrap(),
                "wrong_id" => respond(&mut server, json!("other"), json!({"ok":true,"result":denied()})),
                "wrong_receipt" => respond(&mut server, id, json!({"ok":true,"result":{"proposal_id":"0".repeat(64),"status":"pending"}})),
                "wrong_error" => respond(&mut server, id, json!({"ok":false,"error":{
                    "code":"E_STORE_WRITE","message":"not written","details":{"proposal_id":"0".repeat(64)}
                }})),
                _ => {
                    let mut receipt = denied();
                    receipt["error"]["details"]["proposal_id"] = json!("0".repeat(64));
                    respond(&mut server, id, json!({"ok":true,"result":receipt}));
                }
            }
            drop(server);
            let id = read_req(&mut recovery, "proposal", &json!({"proposal_id":proposal()}));
            respond(&mut recovery, id, json!({"ok":true,"result":{"status":"committed","proposal_id":proposal(),"generation":8,"commit_id":9}}));
        });
        let lost = cli(&["managed", "submit"], Some(&client), &params().to_string(), None, 3);
        assert_eq!(lost["error"]["code"], "E_TRANSPORT");
        assert_eq!(lost["error"]["details"], json!({"proposal_id":proposal()}));
        let guidance = lost["error"]["message"].as_str().unwrap();
        assert!(guidance.contains("managed proposal") && guidance.contains("fresh delegated channel") && guidance.contains("original params and nonce"));
        let found = cli(&["managed", "proposal"], Some(&fresh), &lost["error"]["details"].to_string(), None, 0);
        assert_eq!(found["result"]["commit_id"], 9);
        job.join().unwrap();
    }
}

#[test]
fn failed_preliminary_inspect_does_not_report_a_possible_submission() {
    let (client, mut server) = pair();
    let job = thread::spawn(move || {
        read_req(&mut server, "inspect", &json!({}));
    });
    let lost = cli(&["managed", "submit"], Some(&client), &params().to_string(), None, 3);
    assert_eq!(lost["error"]["code"], "E_TRANSPORT");
    assert!(lost["error"]["details"].get("proposal_id").is_none());
    assert!(lost["error"]["message"].as_str().unwrap().contains("submit was not sent"));
    job.join().unwrap();
}

#[test]
fn uncertain_operator_mutation_guides_inspection_without_a_receipt() {
    let dir = zorn_cli::pipeline::Scratch::new("managed-cli-operator").unwrap();
    let path = dir.0.join("operator.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let job = thread::spawn(move || {
        for method in ["checkpoint", "resume"] {
            let (stream, _) = listener.accept().unwrap();
            read_req(&mut BufReader::new(stream), method, &json!({}));
        }
    });
    for method in ["checkpoint", "resume"] {
        let lost = cli(&["operator", "--socket", path.to_str().unwrap(), method], None, "{}", None, 3);
        assert_eq!(lost["error"]["code"], "E_TRANSPORT");
        assert!(lost["error"]["details"].get("proposal_id").is_none());
        assert!(lost["error"]["message"].as_str().unwrap().contains("inspect the service before repeating"));
    }
    job.join().unwrap();
}

#[test]
fn rejected_submission_is_not_a_successful_query() {
    let (client, mut server) = pair();
    let job = thread::spawn(move || {
        inspect(&mut server);
        let id = read_req(&mut server, "submit", &params());
        respond(&mut server, id, json!({"ok":true,"result":denied()}));
    });
    let rejected = cli(&["managed", "submit"], Some(&client), &params().to_string(), None, 4);
    assert_eq!(rejected["error"]["code"], "E_CAP_NOT_GRANTED");
    assert_eq!(rejected["error"]["details"]["proposal_id"], proposal());
    job.join().unwrap();
}

#[test]
fn compiler_diagnostics_survive_remote_verification() {
    let (client, mut server) = pair();
    let mut verify = params();
    verify.as_object_mut().unwrap().remove("nonce");
    let input = verify.to_string();
    let diagnostics = json!([{"code":"E_PARSE_TOO_DEEP","severity":"error","message":"too deep","span":{"file":"patch.zorn","start":1,"end":2,"line":1,"col":2,"end_line":1,"end_col":3},"details":{}}]);
    let ds = diagnostics.clone();
    let job = thread::spawn(move || {
        let id = read_req(&mut server, "verify", &verify);
        respond(&mut server, id, json!({"ok":false,"error":{"code":"E_PARSE_TOO_DEEP","message":"too deep","details":{"diagnostics":ds}}}));
    });
    let invalid = cli(&["managed", "verify"], Some(&client), &input, None, 1);
    // The remote diagnostic arrives unchanged; the CLI adds the guide topic of its code (§8.3.1).
    let mut expected = diagnostics.clone();
    expected[0]["doc"] = json!({"topic": "syntax", "command": "zorn doc syntax"});
    assert_eq!(invalid["diagnostics"], expected);
    job.join().unwrap();
}

struct Dir(PathBuf);
impl Drop for Dir { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }

#[test]
fn roles_and_explicit_addresses_never_fall_back_to_discovery() {
    let pid = std::process::id();
    let dir = Dir(PathBuf::from(format!("/tmp/zorn-managed-cli-{pid}")));
    std::fs::DirBuilder::new().mode(0o700).create(&dir.0).unwrap();
    let path = dir.0.join(format!("meter-{pid}.sock"));
    let legacy = UnixListener::bind(&path).unwrap();
    legacy.set_nonblocking(true).unwrap();
    std::fs::write(dir.0.join(format!("meter-{pid}.json")), json!({"pid":pid,"cell_name":"meter","socket":path,"started_at":0,"project_dir":dir.0,"store_dir":null}).to_string()).unwrap();
    let op = dir.0.join("operator.sock");
    let listener = UnixListener::bind(&op).unwrap();
    let socket = op.to_str().unwrap();
    for (args, input, exit) in [
        (vec!["managed", "inspect"], "{}", 2),
        // Rejected before stdin is read: more input than a pipe buffer holds.
        (vec!["managed", "inspect"], &" ".repeat(2 * REQUEST_LINE_LIMIT), 2),
        (vec!["managed", "--fd", "2", "inspect"], "{}", 2),
        (vec!["managed", "--fd", "999999", "inspect"], "{}", 3),
        (vec!["managed", "--fd", "999999", "approve"], "{}", 2),
        (vec!["operator", "--socket", socket, "submit"], "{}", 2),
        (vec!["operator", "--socket", socket, "checkpoint"], "{} {}", 2),
        (vec!["managed", "--fd", "999999", "inspect"], &" ".repeat(REQUEST_LINE_LIMIT + 1), 2),
    ] { cli(&args, None, input, Some(&dir.0), exit); }
    assert_eq!(legacy.accept().unwrap_err().kind(), io::ErrorKind::WouldBlock);
    let job = thread::spawn(move || {
        let mut server = BufReader::new(listener.accept().unwrap().0);
        let id = read_req(&mut server, "restart", &json!({}));
        respond(&mut server, id, json!({"ok":true,"result":{"status":"starting"}}));
    });
    let reply = cli(&["operator", "--socket", socket, "restart"], None, "{}", Some(&dir.0), 0);
    assert_eq!(reply["result"]["status"], "starting");
    job.join().unwrap();
}

mod streaming {
    use super::*;
    use std::fs;
    use zorn_cli::managed_transfer::{Artifact, CHUNK_MAX, Chunk};

    const HANDLE: &str = "11111111111111111111111111111111";
    const COMMIT: u64 = u64::MAX - 1;
    const NONCE: &str = "22222222222222222222222222222222";

    fn read(server: &mut BufReader<UnixStream>, version: u64, method: &str) -> (Value, Value) {
        let line = zorn_cli::managed_wire::read_request_line(server).unwrap().unwrap();
        let req: Value = serde_json::from_slice(&line).unwrap();
        assert_eq!(req["v"], version);
        assert_eq!(req["method"], method);
        (req["id"].clone(), req["params"].clone())
    }

    fn send(server: &mut BufReader<UnixStream>, version: u64, id: Value, mut reply: Value) {
        reply["v"] = json!(version);
        reply["id"] = id;
        writeln!(server.get_mut(), "{reply}").unwrap();
    }

    fn ok(server: &mut BufReader<UnixStream>, id: Value, result: Value) {
        send(server, 3, id, json!({"ok": true, "result": result}));
    }

    fn negotiate(server: &mut BufReader<UnixStream>) {
        let (id, params) = read(server, 2, "negotiate");
        assert_eq!(params, json!({"versions": [3]}));
        send(server, 2, id, json!({"ok": true, "result": {"version": 3}}));
    }

    fn close(server: &mut BufReader<UnixStream>) {
        let (id, params) = read(server, 3, "transfer_close");
        assert_eq!(params, json!({"transfer_id": HANDLE}));
        ok(server, id, json!({}));
    }

    fn chunks_down(server: &mut BufReader<UnixStream>, bytes: &[u8]) {
        let mut offset = 0;
        for chunk in bytes.chunks(CHUNK_MAX as usize) {
            let (id, params) = read(server, 3, "get_chunk");
            assert_eq!(params, json!({"transfer_id": HANDLE, "offset": offset, "length": chunk.len()}));
            ok(server, id, json!(Chunk::new(offset, chunk)));
            offset += chunk.len() as u64;
        }
    }

    fn chunks_up(server: &mut BufReader<UnixStream>, bytes: &[u8], hash: &str) {
        let (id, params) = read(server, 3, "patch_open");
        let patch = Artifact::of(bytes);
        assert_eq!(params, json!({"base_commit": COMMIT, "base_ir_hash": hash, "patch": patch}));
        ok(server, id, json!({"transfer_id": HANDLE}));
        let mut offset = 0;
        for expected in bytes.chunks(CHUNK_MAX as usize) {
            let (id, params) = read(server, 3, "put_chunk");
            assert_eq!(params["transfer_id"], HANDLE);
            assert_eq!(params.as_object().unwrap().len(), 2);
            let chunk: Chunk = serde_json::from_value(params["chunk"].clone()).unwrap();
            assert_eq!(chunk.offset, offset);
            assert_eq!(&chunk.decode().unwrap(), expected);
            offset += chunk.length;
            ok(server, id, json!({"next_offset": offset}));
        }
        let (id, params) = read(server, 3, "put_seal");
        assert_eq!(params, json!({"transfer_id": HANDLE}));
        ok(server, id, json!({"artifact": patch}));
    }

    fn dir(suffix: &str) -> Dir {
        let dir = Dir(std::env::temp_dir().join(format!("zorn-cli-wire3-{}-{suffix}", std::process::id())));
        fs::DirBuilder::new().mode(0o700).create(&dir.0).unwrap();
        dir
    }

    #[test]
    fn exact_source_offline_prepare_and_retry_of_a_large_escaped_patch() {
        let dir = dir("handoff");
        let source_member = dir.0.join("original.zorn");
        let pristine = dir.0.join("authorized.zornproj");
        let base_path = dir.0.join("base.zorn");
        let reply_path = dir.0.join("reply.json");
        let edited = dir.0.join("edited.zorn");
        let patch_path = dir.0.join("patch.zorn");
        let seed = include_str!("../../../../tests/projects/work_queue/expected.zorn");
        // Put a multibyte scalar across the exact first transport boundary.
        let first = format!("// {}𐐷\n", "x".repeat(CHUNK_MAX as usize - 4));
        let base_doc = format!("/// {}\n", r#"é "\\""#.repeat(16)).repeat(11_000);
        let seed = format!("{first}{seed}").replacen("fn queue_pop(", &format!("{base_doc}fn queue_pop("), 1);
        fs::write(&source_member, seed).unwrap();
        fs::write(&pristine, r#"{"format":"zorn.project/v1","sources":["original.zorn"]}"#).unwrap();
        let packed = cli(&["pack", pristine.to_str().unwrap()], None, "", None, 0);
        let bytes = packed["result"]["text"].as_str().unwrap().as_bytes();
        assert!(bytes.len() > REQUEST_LINE_LIMIT);
        assert!(std::str::from_utf8(&bytes[..CHUNK_MAX as usize]).is_err());
        let hash = packed["result"]["ir_hash"].as_str().unwrap();
        let artifact = Artifact::of(bytes);

        let (client, mut server) = pair();
        thread::scope(|scope| {
            let job = scope.spawn(|| {
                negotiate(&mut server);
                let (id, params) = read(&mut server, 3, "source_open");
                assert_eq!(params, json!({}));
                ok(&mut server, id, json!({"transfer_id": HANDLE, "artifact": artifact, "commit_id": COMMIT, "ir_hash": hash}));
                chunks_down(&mut server, bytes);
                close(&mut server);
            });
            let result = cli(&["managed", "source", "--wire", "3", "--out", base_path.to_str().unwrap()],
                Some(&client), "{}", Some(&dir.0), 0);
            job.join().unwrap();
            assert_eq!(result["result"], json!({"format": "zorn.managed-source/v3",
                "commit_id": COMMIT, "ir_hash": hash, "artifact": artifact}));
            assert_eq!(fs::read(&base_path).unwrap(), bytes);
            fs::write(&reply_path, result.to_string()).unwrap();
        });

        let new_doc = format!("/// {}\n", r#"Grüße 𐐷 "\\""#.repeat(16)).repeat(8_000);
        let edit = packed["result"]["text"].as_str().unwrap().replacen(&base_doc, &new_doc, 1);
        assert!(edit.contains("Grüße"));
        fs::write(&edited, edit).unwrap();
        let prepared = cli(&["prepare", reply_path.to_str().unwrap(), pristine.to_str().unwrap(), edited.to_str().unwrap(),
            "--base-source", base_path.to_str().unwrap(), "--patch-out", patch_path.to_str().unwrap(), "--nonce", NONCE],
            None, "", Some(&dir.0), 0);
        let patch = fs::read_to_string(&patch_path).unwrap();
        assert!(patch.len() > REQUEST_LINE_LIMIT);
        assert!(serde_json::to_string(&patch).unwrap().len() > patch.len() + (200 << 10));
        let input = prepared.to_string();
        let expected = SubmitParams { base_commit: COMMIT, base_ir_hash: hash.parse().unwrap(),
            nonce: NONCE.parse().unwrap(), source: patch.clone() }.proposal_id("work_queue");

        // A live head can have the same IR hash but a different commit.
        let (client, mut server) = pair();
        thread::scope(|scope| {
            let job = scope.spawn(|| {
                negotiate(&mut server);
                chunks_up(&mut server, patch.as_bytes(), hash);
                let (id, params) = read(&mut server, 3, "verify");
                assert_eq!(params, json!({"transfer_id": HANDLE}));
                send(&mut server, 3, id, json!({"ok": false, "error": {
                    "code": "E_PATCH_STALE_BASE", "message": "stale", "details": {
                        "base_commit": COMMIT, "commit_id": u64::MAX, "base_ir_hash": hash, "ir_hash": hash
                    }
                }}));
                close(&mut server);
            });
            let result = cli(&["managed", "verify", "--wire", "3", "--in", patch_path.to_str().unwrap()],
                Some(&client), &prepared["result"].to_string(), Some(&dir.0), 4);
            job.join().unwrap();
            assert_eq!(result["error"]["details"]["commit_id"], u64::MAX);
            assert_eq!(result["error"]["details"]["base_commit"], COMMIT);
        });

        // Simulate a reply lost after commit. A fresh stream gets the identical upload and nonce,
        // and returns the original receipt even though that base is now stale.
        for lost in [true, false] {
            let (client, mut server) = pair();
            thread::scope(|scope| {
                let job = scope.spawn(|| {
                    negotiate(&mut server);
                    chunks_up(&mut server, patch.as_bytes(), hash);
                    let (id, params) = read(&mut server, 3, "inspect");
                    assert_eq!(params, json!({}));
                    ok(&mut server, id, json!({"cell": "work_queue", "status": "ready"}));
                    let (id, params) = read(&mut server, 3, "submit");
                    assert_eq!(params, json!({"transfer_id": HANDLE, "nonce": NONCE}));
                    if lost {
                        server.get_mut().shutdown(std::net::Shutdown::Both).unwrap();
                    } else {
                        ok(&mut server, id, json!({"status": "committed", "proposal_id": expected,
                            "commit_id": u64::MAX, "generation": 2}));
                        close(&mut server);
                    }
                });
                let result = cli(&["managed", "submit", "--wire", "3", "--in", patch_path.to_str().unwrap()],
                    Some(&client), &input, Some(&dir.0), if lost { 3 } else { 0 });
                job.join().unwrap();
                if lost {
                    assert_eq!(result["error"]["code"], "E_TRANSPORT");
                    assert_eq!(result["error"]["details"]["proposal_id"], expected.as_str());
                } else {
                    assert_eq!(result["result"]["proposal_id"], expected.as_str());
                    assert_eq!(result["result"]["commit_id"], u64::MAX);
                }
            });
        }
    }

    #[test]
    fn invalid_artifacts_fail_before_use_or_publication() {
        let dir = dir("invalid");
        let path = dir.0.join("artifact.zorn");
        let artifact = Artifact::of(b"valid");
        let params = json!({"format":"zorn.managed-patch/v3", "base_commit":COMMIT,
            "base_ir_hash":"a".repeat(64), "patch":artifact, "nonce":NONCE}).to_string();
        let upload = ["managed", "--fd", "999999", "--wire", "3", "submit", "--in", path.to_str().unwrap()];
        for (contents, reason) in [(b"val".as_slice(), "length"), (b"other", "digest")] {
            fs::write(&path, contents).unwrap();
            let result = cli(&upload, None, &params, Some(&dir.0), 2);
            assert_eq!(result["error"]["code"], "E_TRANSFER_INVALID");
            assert_eq!(result["error"]["details"]["reason"], reason);
        }

        for (bytes, descriptor, reason) in [
            (b"other".as_slice(), artifact, "digest"),
            (b"\xf0\x80", Artifact::of(b"\xf0\x80"), "utf8")
        ] {
            let (client, mut server) = pair();
            thread::scope(|scope| {
                let job = scope.spawn(|| {
                    negotiate(&mut server);
                    let (id, _) = read(&mut server, 3, "source_open");
                    ok(&mut server, id, json!({"transfer_id": HANDLE, "artifact": descriptor,
                        "commit_id": COMMIT, "ir_hash": "a".repeat(64)}));
                    chunks_down(&mut server, bytes);
                    close(&mut server);
                });
                let result = cli(&["managed", "--wire", "3", "source", "--out", path.to_str().unwrap()],
                    Some(&client), "{}", Some(&dir.0), 4);
                job.join().unwrap();
                assert_eq!(result["error"]["code"], "E_TRANSFER_INVALID");
                assert_eq!(result["error"]["details"]["reason"], reason);
                assert_eq!(fs::read(&path).unwrap(), b"other");
                assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
            });
        }
    }

    #[test]
    fn operator_reviews_exact_bytes_and_approves_the_returned_intent() {
        let dir = dir("review");
        let socket = dir.0.join("operator.sock");
        let output = dir.0.join("reviewed.zorn");
        let listener = UnixListener::bind(&socket).unwrap();
        let bytes = "// héllo 𐐷 \\".repeat(15_000).into_bytes();
        let proposal = "e".repeat(64);
        let approval = json!({"proposal_id": proposal, "base_commit": COMMIT, "base_ir_hash": "a".repeat(64),
            "patch": Artifact::of(&bytes), "candidate_ir_hash": "b".repeat(64), "added_caps": ["log"]});
        thread::scope(|scope| {
            let job = scope.spawn(|| {
                let mut server = BufReader::new(listener.accept().unwrap().0);
                negotiate(&mut server);
                let (id, params) = read(&mut server, 3, "review_open");
                assert_eq!(params, json!({"proposal_id": proposal}));
                ok(&mut server, id, json!({"transfer_id": HANDLE, "cell": "meter", "approval": approval,
                    "decision": "pending", "receipt": {"status": "pending", "proposal_id": proposal}}));
                chunks_down(&mut server, &bytes);
                close(&mut server);
                let mut server = BufReader::new(listener.accept().unwrap().0);
                negotiate(&mut server);
                let (id, params) = read(&mut server, 3, "approve");
                assert_eq!(params, json!({"approval": approval}));
                ok(&mut server, id, json!({"status": "committed", "proposal_id": proposal,
                    "commit_id": u64::MAX, "generation": 2}));
            });
            let reviewed = cli(&["operator", "--socket", socket.to_str().unwrap(), "--wire", "3",
                "review", "--out", output.to_str().unwrap()], None, &json!({"proposal_id": proposal}).to_string(), None, 0);
            assert!(reviewed["result"].get("transfer_id").is_none());
            assert_eq!(reviewed["result"]["approval"], approval);
            assert_eq!(fs::read(&output).unwrap(), bytes);
            let result = cli(&["operator", "--socket", socket.to_str().unwrap(), "--wire", "3", "approve"],
                None, &json!({"approval": reviewed["result"]["approval"]}).to_string(), None, 0);
            assert_eq!(result["result"]["proposal_id"], proposal);
            job.join().unwrap();
        });
    }

    #[test]
    fn legacy_peer_reports_the_required_protocol_and_low_level_verbs_are_private() {
        let (client, mut server) = pair();
        let job = thread::spawn(move || {
            let (id, params) = read(&mut server, 2, "negotiate");
            assert_eq!(params, json!({"versions": [3]}));
            respond(&mut server, id, json!({"ok": false, "error": {"code": "E_UNKNOWN_METHOD",
                "message": "unknown", "details": {}}}));
        });
        let result = cli(&["managed", "--wire", "3", "inspect"], Some(&client), "{}", None, 4);
        job.join().unwrap();
        assert_eq!(result["error"]["code"], "E_PROTOCOL_VERSION");
        assert_eq!(result["error"]["details"]["supported"], json!([2]));
        for method in ["exec", "get_chunk", "patch_open", "source_open", "approve"] {
            cli(&["managed", "--fd", "999999", "--wire", "3", method], None, "{}", None, 2);
        }
    }
}
