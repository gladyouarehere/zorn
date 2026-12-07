use std::io::{BufReader, Cursor};

use al_cli::managed_wire::*;
use serde_json::{Value, json, value::RawValue};

const BASE: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const NONCE: &str = "1234567890abcdef1234567890abcdef";
const UTF8_ID: &str = "3a0a4dd4826399820f84c1f7ee6d161ed4f16ac2d8f902cc31b9137c5b134abd";

fn request(endpoint: Endpoint, method: &str, params: &str) -> Request {
    Request::from_params(endpoint, "req-7".into(), method, params).unwrap()
}

fn submit(line: &str) -> SubmitParams {
    let decoded = Request::decode(Endpoint::Agent, line.as_bytes()).unwrap();
    let Method::Agent(AgentMethod::Submit(params)) = decoded.method else {
        panic!("expected a submit request");
    };
    params
}

#[test]
fn proposal_identity_uses_exact_decoded_source_and_all_domain_fields() {
    // Python: sha256(json.dumps(preimage, sort_keys=True, ensure_ascii=False,
    //                          separators=(',', ':')).encode('utf-8')).hexdigest()
    let ascii = SubmitParams {
        base_commit: 17,
        base_ir_hash: "a".repeat(64).parse().unwrap(),
        source: "patch counter {}".into(),
        nonce: "0".repeat(32).parse().unwrap(),
    };
    assert_eq!(
        ascii.proposal_id("counter").as_str(),
        "82ade5773f1eb19ad1684190c22165017653c2ba0a44b63de4c70b8ca9122155",
    );
    let plain = format!(
        r#"{{"v":2,"id":"first","method":"submit","params":{{"base_commit":{},"base_ir_hash":"{BASE}","source":"// Grüße \"雪\"\npatch counter {{}}\n","nonce":"{NONCE}"}}}}"#,
        u64::MAX,
    );
    let escaped = format!(
        r#"{{"params":{{"source":"\/\/ Gr\u00fc\u00dfe \u0022\u96ea\u0022\u000apatch counter {{}}\u000a","nonce":"{NONCE}","base_ir_hash":"\u0030{}","base_commit":{}}},"method":"subm\u0069t","id":"other","v":2}}"#,
        &BASE[1..],
        u64::MAX,
    );
    let params = submit(&plain);
    assert_eq!(params, submit(&escaped));
    assert_eq!(params.source, "// Grüße \"雪\"\npatch counter {}\n");
    assert_eq!(params.proposal_id("counter").as_str(), UTF8_ID);
    assert_ne!(params.proposal_id("another").as_str(), UTF8_ID);
    for different in [
        SubmitParams {
            base_commit: params.base_commit - 1,
            ..params.clone()
        },
        SubmitParams {
            base_ir_hash: "b".repeat(64).parse().unwrap(),
            ..params.clone()
        },
        SubmitParams {
            source: format!("{} ", params.source),
            ..params.clone()
        },
        SubmitParams {
            nonce: "1".repeat(32).parse().unwrap(),
            ..params.clone()
        },
    ] {
        assert_ne!(different.proposal_id("counter").as_str(), UTF8_ID);
    }
}

#[test]
fn endpoint_dispatch_tables_do_not_mix_roles_or_expose_v1() {
    let patch = format!(r#"{{"base_commit":0,"base_ir_hash":"{BASE}","source":""}}"#);
    let submit = format!(r#"{{"nonce":"{NONCE}",{}"#, &patch[1..]);
    let proposal = format!(r#"{{"proposal_id":"{BASE}"}}"#);
    for (endpoint, other, methods) in [
        (
            Endpoint::Agent,
            Endpoint::Operator,
            [
                ("inspect", "{}"),
                ("source", "{}"),
                ("state", r#"{"offset":0,"depth":18446744073709551615}"#),
                ("verify", patch.as_str()),
                ("submit", submit.as_str()),
                ("proposal", proposal.as_str()),
            ],
        ),
        (
            Endpoint::Operator,
            Endpoint::Agent,
            [
                ("review", proposal.as_str()),
                ("approve", proposal.as_str()),
                ("deny", proposal.as_str()),
                ("checkpoint", "{}"),
                ("resume", "{}"),
                ("restart", "{}"),
            ],
        ),
    ] {
        for (method, params) in methods {
            let original = request(endpoint, method, params);
            let frame = original.encode().unwrap();
            let mut reader = BufReader::with_capacity(3, frame.as_slice());
            let line = read_request_line(&mut reader).unwrap().unwrap();
            assert_eq!(Request::decode(endpoint, &line).unwrap(), original);
            let error = Request::decode(other, &line).unwrap_err();
            assert_eq!(error.id.as_deref(), Some("req-7"));
            assert_eq!(error.error.code, "E_UNKNOWN_METHOD");
        }
        for name in [
            "patch",
            "eval",
            "exec",
            "call",
            "apply",
            "shutdown",
            "interrupt",
            "ping",
            "grant",
        ] {
            let error = Request::from_params(endpoint, "req-7".into(), name, "{}").unwrap_err();
            assert_eq!(error.error.code, "E_UNKNOWN_METHOD", "{name}");
        }
    }
}

#[test]
fn malformed_requests_never_produce_a_dispatchable_method() {
    let rejects = |line: &str| {
        let error = Request::decode(Endpoint::Agent, line.as_bytes()).unwrap_err();
        assert_eq!(error.error.code, "E_BAD_REQUEST", "{line}");
        error.id
    };
    for bad in [
        "0",
        "1",
        "3",
        "-2",
        "2.0",
        "2e0",
        r#""2""#,
        "true",
        "null",
        "18446744073709551616",
    ] {
        assert_eq!(
            rejects(&format!(
                r#"{{"v":{bad},"id":"a","method":"inspect","params":{{}}}}"#
            ))
            .as_deref(),
            Some("a")
        );
    }
    for line in [
        r#"{"v":2,"v":2,"id":"a","method":"inspect","params":{}}"#,
        r#"{"v":2,"id":"a","method":"inspect","method":"source","params":{}}"#,
        r#"{"v":2,"id":"a","method":"inspect","params":{},"par\u0061ms":{}}"#,
        r#"{"v":2,"id":"a","method":"inspect","params":{},"role":"operator"}"#,
        r#"{"v":2,"id":"a","method":"inspect","params":{},"cell":"another"}"#,
        r#"{"v":2,"id":"a","method":"inspect","params":{},"timeout_ms":1}"#,
        r#"{"v":2,"id":"a","method":"inspect"}"#,
        r#"{"v":2,"id":"a","method":1,"params":{}}"#,
        r#"{"v":2,"id":"a","method":"state","params":{"limit":1,"l\u0069mit":2}}"#,
        r#"{"v":2,"id":"a","method":"resume","params":{"depth":1,"depth":2}}"#,
        r#"{"v":2,"id":"a","method":"source","params":{"format":"ir"}}"#,
        r#"{"v":2,"id":"a","method":"inspect","params":[]}"#,
        r#"{"v":2,"id":"a","method":"verify","params":[0,"",""]}"#,
        r#"{"v":2,"id":"a","method":"inspect","params":null}"#,
    ] {
        assert_eq!(rejects(line).as_deref(), Some("a"), "{line}");
    }
    for line in [
        r#"{"v":2,"id":"a","\u0069d":"a","method":"inspect","params":{}}"#,
        r#"{"v":2,"id":1,"method":"inspect","params":{}}"#,
        r#"{"v":2,"method":"inspect","params":{}}"#,
        r#"{"v":2,"id":"a","method":"inspect","params":{}"#,
        r#"[2,"a","inspect",{}]"#,
    ] {
        assert_eq!(rejects(line), None, "{line}");
    }
    assert!(Request::decode(Endpoint::Agent, b"\xFF").is_err());
    assert!(Request::decode(Endpoint::Agent, b"{}\n{}").is_err());

    let rejects = |method: &str, params: &str| {
        let err = Request::from_params(Endpoint::Agent, "a".into(), method, params).unwrap_err();
        assert_eq!(err.error.code, "E_BAD_REQUEST", "{method} {params}");
    };
    for bad in [
        "-1",
        "-0",
        "18446744073709551616",
        "1.5",
        "1e0",
        r#""1""#,
        "true",
        "null",
        "[]",
    ] {
        rejects("state", &format!(r#"{{"offset":{bad}}}"#));
        rejects(
            "verify",
            &format!(r#"{{"base_commit":{bad},"base_ir_hash":"{BASE}","source":"ok"}}"#),
        );
    }
    rejects("state", r#"{"path":null}"#);
    rejects("state", r#"{"path":3}"#);
    rejects("state", r#"{"depth":null}"#);
    rejects("state", r#"{"limit":null}"#);
    rejects(
        "verify",
        &format!(r#"{{"base_commit":0,"base_ir_hash":"{BASE}","source":{{}}}}"#),
    );
    for bad in [
        BASE[..63].into(),
        format!("{BASE}0"),
        BASE.to_uppercase(),
        "é".repeat(32),
        "g".repeat(64),
    ] {
        rejects(
            "verify",
            &format!(r#"{{"base_commit":0,"base_ir_hash":"{bad}","source":"ok"}}"#),
        );
        rejects("proposal", &format!(r#"{{"proposal_id":"{bad}"}}"#));
    }
    for bad in [
        NONCE[..31].into(),
        format!("{NONCE}0"),
        NONCE.to_uppercase(),
        "é".repeat(16),
        "g".repeat(32),
    ] {
        rejects(
            "submit",
            &format!(
                r#"{{"base_commit":0,"base_ir_hash":"{BASE}","source":"ok","nonce":"{bad}"}}"#
            ),
        );
    }
    let patch = format!(r#"{{"base_commit":1,"base_ir_hash":"{BASE}","source":"ok""#);
    rejects("submit", &format!("{patch}}}"));
    rejects("verify", &format!(r#"{patch},"nonce":"{NONCE}"}}"#));
    for key in [
        "bundle",
        "path",
        "ir",
        "grant",
        "note",
        "snapshot",
        "so_path",
        "toolchain",
    ] {
        rejects(
            "submit",
            &format!(r#"{patch},"nonce":"{NONCE}","{key}":"other"}}"#),
        );
    }
}

#[test]
fn request_reader_enforces_byte_limit_before_dispatch_and_keeps_next_line() {
    let prefix = format!(
        r#"{{"v":2,"id":"req-7","method":"submit","params":{{"base_commit":0,"base_ir_hash":"{BASE}","nonce":"{NONCE}","source":""#
    );
    let suffix = "\"}}";
    let exact = format!(
        "{prefix}{}{suffix}",
        "x".repeat(REQUEST_LINE_LIMIT - prefix.len() - suffix.len())
    );
    let stream =
        format!("{exact}\n{{\"v\":2,\"id\":\"next\",\"method\":\"source\",\"params\":{{}}}}\n");
    let mut reader = BufReader::with_capacity(251, stream.as_bytes());
    let line = read_request_line(&mut reader).unwrap().unwrap();
    assert_eq!(line.len(), REQUEST_LINE_LIMIT);
    let call = Request::decode(Endpoint::Agent, &line).unwrap();
    assert_eq!(call.encode().unwrap().len(), REQUEST_LINE_LIMIT + 1);
    let next = read_request_line(&mut reader).unwrap().unwrap();
    assert_eq!(Request::decode(Endpoint::Agent, &next).unwrap().id, "next");
    assert!(read_request_line(&mut reader).unwrap().is_none());

    let over = format!("{exact} \n");
    let mut unbuffered = Cursor::new(over.as_bytes());
    assert!(matches!(
        read_request_line(&mut unbuffered),
        Err(WireError::Limit)
    ));
    assert_eq!(unbuffered.position(), 0);
    let mut fragmented = BufReader::with_capacity(251, over.as_bytes());
    assert!(matches!(
        read_request_line(&mut fragmented),
        Err(WireError::Limit)
    ));
    assert!(Request::decode(Endpoint::Agent, &over.as_bytes()[..REQUEST_LINE_LIMIT + 1]).is_err());
    assert!(matches!(
        read_request_line(&mut exact.as_bytes()),
        Err(WireError::Incomplete)
    ));
    assert!(matches!(
        Request {
            id: format!("{}x", call.id),
            method: call.method
        }
        .encode(),
        Err(WireError::Limit)
    ));
}

#[test]
fn malformed_or_uncorrelated_replies_do_not_report_success_or_refusal() {
    let call = request(Endpoint::Operator, "resume", "{}");
    for line in [
        r#"{"v":2,"id":"other","ok":true,"result":{"status":"running"}}"#,
        r#"{"v":1,"id":"req-7","ok":true,"result":{"status":"running"}}"#,
        r#"{"v":2.0,"id":"req-7","ok":true,"result":{"status":"running"}}"#,
        r#"{"v":2,"id":"req-7","id":"req-7","ok":true,"result":{"status":"running"}}"#,
        r#"{"v":2,"id":"req-7","ok":true,"result":{"status":"running","status":"parked"}}"#,
        r#"{"v":2,"id":"req-7","ok":true,"result":["running"]}"#,
        r#"{"v":2,"id":"req-7","ok":true,"result":{"status":"ready"}}"#,
        r#"{"v":2,"id":"req-7","ok":true,"result":{"status":"running","path":"/tmp/bogus"}}"#,
        r#"{"v":2,"id":"req-7","ok":true,"result":{"status":"running"},"error":null}"#,
        r#"{"v":2,"id":"req-7","ok":false,"result":null,"error":{"code":"E_NOT_PARKED","message":"error","details":{}}}"#,
        r#"{"v":2,"id":"req-7","ok":false,"error":{"code":"E_NOT_PARKED","message":"error","details":[]}}"#,
        r#"{"v":2,"id":"req-7","ok":false,"error":{"code":"E_NOT_PARKED","message":"error"}}"#,
        r#"{"v":2,"id":"req-7","ok":false,"error":{"code":"E_NOT_PARKED","message":"error","details":{},"other":1}}"#,
    ] {
        assert!(call.decode_reply(line.as_bytes()).is_err(), "{line}");
    }
    let reply = Ok(Success::Operator(OperatorResult::Resume(ResumeResult {
        status: HostStatus::Running,
    })));
    let frame = encode_reply(&call.id, &reply).unwrap();
    assert!(matches!(
        call.decode_reply(&frame[..frame.len() - 1])
            .unwrap()
            .unwrap(),
        Success::Operator(OperatorResult::Resume(ResumeResult {
            status: HostStatus::Running
        }))
    ));
    assert!(matches!(
        read_response_line(&mut &frame[..frame.len() - 1]),
        Err(WireError::Incomplete)
    ));
}

fn decode_result(call: &Request, result: &Value) -> Result<Reply, WireError> {
    let line = json!({"v":2, "id":call.id, "ok":true, "result":result}).to_string();
    call.decode_reply(line.as_bytes())
}

#[test]
fn receipt_status_requires_its_full_outcome_and_keeps_diagnostics() {
    let call = request(
        Endpoint::Agent,
        "proposal",
        &json!({"proposal_id": UTF8_ID}).to_string(),
    );
    let mut error =
        RpcError::with_reason("E_CAP_NOT_GRANTED", "denied by operator", "operator_denied");
    error.details.insert("diagnostics".into(), json!([{ "code": "E_CAP_NOT_GRANTED", "message": "log not granted", "span": {"start":1, "end":2} }]));
    for receipt in [
        Receipt::Pending {
            proposal_id: UTF8_ID.parse().unwrap(),
        },
        Receipt::Dispatching {
            proposal_id: UTF8_ID.parse().unwrap(),
        },
        Receipt::Committed {
            proposal_id: UTF8_ID.parse().unwrap(),
            commit_id: u64::MAX,
            generation: 1,
        },
        Receipt::Denied {
            proposal_id: UTF8_ID.parse().unwrap(),
            error: error.clone(),
        },
        Receipt::Failed {
            proposal_id: UTF8_ID.parse().unwrap(),
            error: error.clone(),
        },
        Receipt::NotCommitted {
            proposal_id: UTF8_ID.parse().unwrap(),
            error: error.clone(),
        },
    ] {
        let reply = Ok(Success::Agent(AgentResult::Proposal(receipt.clone())));
        let frame = encode_reply(&call.id, &reply).unwrap();
        let Success::Agent(AgentResult::Proposal(actual)) = call
            .decode_reply(&frame[..frame.len() - 1])
            .unwrap()
            .unwrap()
        else {
            panic!("expected receipt");
        };
        assert_eq!(actual, receipt);
        assert_eq!(actual.proposal_id().as_str(), UTF8_ID);
    }
    for params in [
        json!({"proposal_id": "0", "status": "pending"}),
        json!({"proposal_id": UTF8_ID, "status": "pending", "commit_id": 0}),
        json!({"proposal_id": UTF8_ID, "status": "committed", "commit_id": 1}),
        json!({"proposal_id": UTF8_ID, "status": "committed", "commit_id": 1, "generation": -1}),
        json!({"proposal_id": UTF8_ID, "status": "committed", "commit_id": 1, "generation": 2, "error": null}),
        json!({"proposal_id": UTF8_ID, "status": "denied"}),
        json!({"proposal_id": UTF8_ID, "status": "not_committed", "error": null}),
        json!({"proposal_id": UTF8_ID, "status": "failed", "error": {"code":"oops"}}),
        json!({"proposal_id": UTF8_ID, "status": "installed"}),
    ] {
        assert!(decode_result(&call, &params).is_err(), "{params}");
    }
    let frame = encode_reply(&call.id, &Err(error.clone())).unwrap();
    assert_eq!(
        call.decode_reply(&frame[..frame.len() - 1])
            .unwrap()
            .unwrap_err(),
        error
    );
}

#[test]
fn public_projections_expose_fault_restore_and_checkpoint_fields_only_on_their_role() {
    let inspect = request(Endpoint::Agent, "inspect", "{}");
    let mut projection = json!({
        "cell": "counter", "status":"ready", "host_status":"parked",
        "last_fault": {"kind":"trap", "phase":"step", "tick":22, "gen":2, "tainted":false,
                       "trap":"TRAP_INDEX_OOB", "function":"counter.step", "line":8,"column":1,"expr":"list[9]"},
        "restored_tick":20, "skipped_exec":[{"seq":17,"gen":1,"tick":21,"source":"state.count = 0;"}],
        "commit_id":19,"ir_hash":BASE,"state_type_hash":BASE,"granted":["log"],
    });
    let Success::Agent(AgentResult::Inspect(result)) =
        decode_result(&inspect, &projection).unwrap().unwrap()
    else {
        panic!("expected inspect projection");
    };
    assert_eq!(result.host_status, Some(HostStatus::Parked));
    assert_eq!(result.last_fault.unwrap().expr.as_deref(), Some("list[9]"));
    assert_eq!(result.restored_tick, Some(20));
    assert_eq!(
        result.skipped_exec.unwrap()[0].source.as_deref(),
        Some("state.count = 0;")
    );
    projection["last_fault"]["path"] = json!("/private/code.so");
    assert!(decode_result(&inspect, &projection).is_err());
    assert!(
        decode_result(&inspect, &json!({"cell":"counter", "status":"starting"}))
            .unwrap()
            .is_ok()
    );

    let checkpoint = request(Endpoint::Operator, "checkpoint", "{}");
    let projection = json!({"path":"/private/state.ckpt", "bytes":64, "tick":22});
    assert!(matches!(
        decode_result(&checkpoint, &projection).unwrap().unwrap(),
        Success::Operator(OperatorResult::Checkpoint(CheckpointResult {
            bytes: 64,
            tick: 22,
            ..
        }))
    ));
    assert!(decode_result(&inspect, &projection).is_err());
    assert!(
        decode_result(
            &checkpoint,
            &json!({"path":"/private/state.ckpt", "tick":22})
        )
        .is_err()
    );

    let proposal = json!({"proposal_id": UTF8_ID}).to_string();
    let review = request(Endpoint::Operator, "review", &proposal);
    let projection = json!({"source":"patch counter {}\n", "cell":"counter", "base_commit":19,
        "base_ir_hash":BASE, "candidate_ir_hash":BASE, "added_caps":["log"], "decision":"pending"});
    assert!(matches!(
        decode_result(&review, &projection).unwrap().unwrap(),
        Success::Operator(OperatorResult::Review(ReviewResult {
            decision: Decision::Pending,
            ..
        }))
    ));
    let query = request(Endpoint::Agent, "proposal", &proposal);
    assert!(decode_result(&query, &projection).is_err());
    let restart = request(Endpoint::Operator, "restart", "{}");
    assert!(matches!(
        decode_result(&restart, &json!({"status":"recovering"}))
            .unwrap()
            .unwrap(),
        Success::Operator(OperatorResult::Restart(RestartResult {
            status: ServiceStatus::Recovering
        }))
    ));
}

#[test]
fn response_budget_includes_the_terminator_and_never_sends_partial_json() {
    let call = request(Endpoint::Agent, "state", "{}");
    let make_reply = |value: String| {
        Ok(Success::Agent(AgentResult::State(StateResult {
            type_name: "State".into(),
            type_hash: BASE.parse().unwrap(),
            value: RawValue::from_string(value).unwrap(),
            truncated: false,
            total: None,
        })))
    };
    let baseline = encode_reply(&call.id, &make_reply(r#"{"z":2.50,"a":[]}"#.into())).unwrap();
    let Success::Agent(AgentResult::State(result)) = call
        .decode_reply(&baseline[..baseline.len() - 1])
        .unwrap()
        .unwrap()
    else {
        panic!("expected projected state");
    };
    assert_eq!(result.value.get(), r#"{"z":2.50,"a":[]}"#);
    let overhead = encode_reply(&call.id, &make_reply("\"\"".into()))
        .unwrap()
        .len();
    let n = RESPONSE_FRAME_LIMIT - overhead;
    let exact = encode_reply(&call.id, &make_reply(format!("\"{}\"", "x".repeat(n)))).unwrap();
    assert_eq!(exact.len(), RESPONSE_FRAME_LIMIT);
    assert_eq!(exact.last(), Some(&b'\n'));
    let mut reader = BufReader::with_capacity(4091, exact.as_slice());
    let line = read_response_line(&mut reader).unwrap().unwrap();
    let Success::Agent(AgentResult::State(state)) = call.decode_reply(&line).unwrap().unwrap()
    else {
        panic!("expected a complete result at the limit");
    };
    assert_eq!(state.value.get().len(), n + 2);
    assert!(read_response_line(&mut reader).unwrap().is_none());
    drop((state, line, reader));
    let mut extra_byte = exact;
    extra_byte.insert(extra_byte.len() - 1, b' ');
    assert!(matches!(
        read_response_line(&mut extra_byte.as_slice()),
        Err(WireError::Limit)
    ));
    drop(extra_byte);

    let too_large = make_reply(format!("\"{}\"", "x".repeat(n + 1)));
    let error = encode_reply(&call.id, &too_large).unwrap();
    let mut reader = error.as_slice();
    let line = read_response_line(&mut reader).unwrap().unwrap();
    assert!(read_response_line(&mut reader).unwrap().is_none());
    let refusal = call.decode_reply(&line).unwrap().unwrap_err();
    assert_eq!(refusal.code, "E_BAD_REQUEST");
    assert_eq!(refusal.details["reason"], "result_limit");
}

fn decode3(endpoint: Endpoint, method: &str, params: Value) -> Result<Method3, RpcError> {
    Method3::decode(endpoint, method, &params.to_string())
}

#[test]
fn wire3_tables_bind_transfers_to_roles_and_retire_inline_methods() {
    let id = "0123456789abcdef0123456789abcdef";
    let artifact = json!({"length": 3, "sha256": BASE});
    let Method3::Agent(AgentMethod3::PatchOpen(open)) =
        decode3(Endpoint::Agent, "patch_open", json!({"base_commit": 9007199254740993u64, "base_ir_hash": BASE, "patch": artifact})).unwrap()
    else { panic!("expected patch_open") };
    assert_eq!((open.base_commit, open.patch.length), (9007199254740993, 3));
    assert!(matches!(decode3(Endpoint::Agent, "source_open", json!({})), Ok(Method3::Agent(AgentMethod3::SourceOpen(_)))));
    assert!(matches!(decode3(Endpoint::Agent, "submit", json!({"transfer_id": id, "nonce": NONCE})),
        Ok(Method3::Agent(AgentMethod3::Submit(_)))));
    let approval = json!({"proposal_id": BASE, "base_commit": 1, "base_ir_hash": BASE, "patch": artifact,
        "candidate_ir_hash": BASE, "added_caps": ["log"]});
    assert!(matches!(decode3(Endpoint::Operator, "approve", json!({"approval": approval})),
        Ok(Method3::Operator(OperatorMethod3::Approve(_)))));
    for endpoint in [Endpoint::Agent, Endpoint::Operator] {
        for verb in ["put_status", "put_seal", "transfer_close"] {
            assert!(decode3(endpoint, verb, json!({"transfer_id": id})).is_ok(), "{verb}");
        }
        assert!(decode3(endpoint, "get_chunk", json!({"transfer_id": id, "offset": 0, "length": 1})).is_ok());
    }

    // Roles do not mix, and the whole-text forms are not part of wire 3.
    let unknown = |endpoint, method: &str, params: Value| {
        let e = decode3(endpoint, method, params).unwrap_err();
        assert_eq!(e.code, "E_UNKNOWN_METHOD", "{method}");
    };
    unknown(Endpoint::Agent, "review_open", json!({"proposal_id": BASE}));
    unknown(Endpoint::Agent, "source", json!({}));
    unknown(Endpoint::Agent, "negotiate", json!({"versions": [3]}));
    unknown(Endpoint::Operator, "review", json!({"proposal_id": BASE}));
    unknown(Endpoint::Operator, "source_open", json!({}));
    unknown(Endpoint::Operator, "patch_open", json!({"base_commit": 1, "base_ir_hash": BASE, "patch": artifact}));

    let bad = |endpoint, method: &str, params: Value| {
        let e = decode3(endpoint, method, params.clone()).unwrap_err();
        assert_eq!((e.code.as_str(), &e.details["reason"]), ("E_BAD_REQUEST", &json!("invalid_params")), "{method} {params}");
    };
    // Wire 2 inline params, wrong IDs, unknown fields and non-integer byte counts.
    bad(Endpoint::Agent, "verify", json!({"base_commit": 1, "base_ir_hash": BASE, "source": "x"}));
    bad(Endpoint::Agent, "submit", json!({"base_commit": 1, "base_ir_hash": BASE, "source": "x", "nonce": NONCE}));
    bad(Endpoint::Operator, "approve", json!({"proposal_id": BASE}));
    bad(Endpoint::Operator, "approve", json!({"approval": {"proposal_id": BASE}}));
    bad(Endpoint::Agent, "get_chunk", json!({"transfer_id": id.to_uppercase(), "offset": 0, "length": 1}));
    bad(Endpoint::Agent, "get_chunk", json!({"transfer_id": &id[1..], "offset": 0, "length": 1}));
    for n in [json!(-1), json!(1.0), json!(1e3), json!("1")] {
        bad(Endpoint::Agent, "get_chunk", json!({"transfer_id": id, "offset": n, "length": 1}));
    }
    let wide = format!(r#"{{"transfer_id":"{id}","offset":18446744073709551616,"length":1}}"#);
    assert_eq!(Method3::decode(Endpoint::Agent, "get_chunk", &wide).unwrap_err().code, "E_BAD_REQUEST");
    bad(Endpoint::Agent, "put_chunk", json!({"transfer_id": id, "chunk": {"offset": 0, "length": 1, "sha256": BASE, "data": "QQ==", "x": 0}}));
    bad(Endpoint::Agent, "patch_open", json!({"base_commit": 1, "base_ir_hash": BASE, "patch": {"length": 3}}));
    bad(Endpoint::Agent, "source_open", json!({"commit_id": 1}));
    let dup = Method3::decode(Endpoint::Agent, "put_seal", &format!(r#"{{"transfer_id":"{id}","transfer_id":"{id}"}}"#)).unwrap_err();
    assert_eq!(dup.code, "E_BAD_REQUEST");
    let long = format!(r#"{{"pad":"{}"}}"#, "a".repeat(REQUEST_LINE_LIMIT));
    assert_eq!(Method3::decode(Endpoint::Agent, "inspect", &long).unwrap_err().details["reason"], "invalid_line");
}

#[test]
fn wire3_replies_use_version_three_and_their_own_success_shape() {
    let call = decode3(Endpoint::Operator, "checkpoint", json!({})).unwrap();
    let reply: Reply3 = Ok(Success3::Operator(OperatorResult3::Checkpoint(CheckpointBriefResult { bytes: 7, tick: 2 })));
    let frame = encode_reply3("c.1", &reply).unwrap();
    assert_eq!(frame, b"{\"v\":3,\"id\":\"c.1\",\"ok\":true,\"result\":{\"bytes\":7,\"tick\":2}}\n");
    assert!(call.decode_result(r#"{"bytes":7,"tick":2}"#).is_ok());
    assert!(call.decode_result(r#"{"path":"/x","bytes":7,"tick":2}"#).is_err(), "no private path on wire 3");
    let source = decode3(Endpoint::Agent, "source_open", json!({})).unwrap();
    assert!(source.decode_result(&json!({"transfer_id": "0123456789abcdef0123456789abcdef",
        "artifact": {"length": 0, "sha256": BASE}, "commit_id": 1, "ir_hash": BASE}).to_string()).is_ok());
    assert!(source.decode_result(&json!({"text": "x", "ir_hash": BASE, "commit_id": 1}).to_string()).is_err());

    let error: Reply3 = Err(RpcError::with_reason("E_TRANSFER_STATE", "no", "unknown_transfer"));
    let frame = encode_reply3("e", &error).unwrap();
    let value: Value = serde_json::from_slice(&frame).unwrap();
    assert_eq!((&value["v"], &value["ok"], &value["error"]["details"]["reason"]), (&json!(3), &json!(false), &json!("unknown_transfer")));
}

/// Delegated navigation (DESIGN.md §8.8.3): agent-only methods whose params are exactly one
/// well-formed §8.8 request on both public versions, refused before dispatch otherwise.
#[test]
fn navigation_methods_carry_one_well_formed_request_on_the_agent_endpoint_only() {
    let base = json!({"target": "m0123", "generation": 3, "ir_hash": BASE, "commit_id": 7});
    let symbols = json!({"schema": "agentlang.navigation/v1", "base": base, "query": {"kind": "symbols", "name": "step"},
        "offset": 0, "limit": 64});
    let visual = json!({"schema": "agentlang.navigation/v1", "base": base,
        "query": {"kind": "visible_objects", "frame": {"window": "w", "present": 1}}});
    for request in [&symbols, &visual] {
        let text = request.to_string();
        let call = Request::from_params(Endpoint::Agent, "nav".into(), "navigate", &text).unwrap();
        let Method::Agent(AgentMethod::Navigate(params)) = &call.method else { panic!("navigate") };
        assert_eq!(params.as_str(), text, "the request is kept exactly as received");
        let frame: Value = serde_json::from_slice(&call.encode().unwrap()).unwrap();
        assert_eq!(&frame["params"], request);
        assert!(matches!(decode3(Endpoint::Agent, "navigate", request.clone()), Ok(Method3::Agent(AgentMethod3::Navigate(_)))));
    }
    assert!(matches!(request(Endpoint::Agent, "navigation_base", "{}").method, Method::Agent(AgentMethod::NavigationBase(_))));
    assert!(matches!(decode3(Endpoint::Agent, "navigation_base", json!({})), Ok(Method3::Agent(AgentMethod3::NavigationBase(_)))));

    let mut malformed = Vec::new();
    for (key, value) in [("schema", json!("agentlang.navigation/v2")), ("limit", json!(65)), ("offset", json!(-1)),
        ("source", json!("patch counter base #0 {}")), ("query", json!({"kind": "calls", "def": {"kind": "field", "name": "S.f"}, "direction": "incoming"})),
        ("base", json!({"target": "m0123", "generation": 3, "ir_hash": BASE}))]
    {
        let mut bad = symbols.clone();
        bad[key] = value;
        malformed.push(bad.to_string());
    }
    malformed.push(format!(r#"{{"schema":"agentlang.navigation/v1","schema":"agentlang.navigation/v1","base":{base},"query":{{"kind":"symbols","name":"s"}}}}"#));
    malformed.push("[]".into());
    for text in &malformed {
        let error = Request::from_params(Endpoint::Agent, "nav".into(), "navigate", text).unwrap_err().error;
        assert_eq!((error.code.as_str(), &error.details["reason"]), ("E_BAD_REQUEST", &json!("invalid_params")), "{text}");
        let error = Method3::decode(Endpoint::Agent, "navigate", text).unwrap_err();
        assert_eq!(error.code, "E_BAD_REQUEST", "{text}");
    }
    assert_eq!(Request::from_params(Endpoint::Agent, "nav".into(), "navigation_base", r#"{"cell":"other"}"#)
        .unwrap_err().error.code, "E_BAD_REQUEST");
    for method in ["navigate", "navigation_base"] {
        let params = if method == "navigate" { symbols.to_string() } else { "{}".into() };
        let error = Request::from_params(Endpoint::Operator, "nav".into(), method, &params).unwrap_err().error;
        assert_eq!(error.code, "E_UNKNOWN_METHOD", "{method} is not an operator method");
        assert_eq!(Method3::decode(Endpoint::Operator, method, &params).unwrap_err().code, "E_UNKNOWN_METHOD");
    }

    // The reply is the §8.8 result object; the base result is exactly `{base}`.
    let call = request(Endpoint::Agent, "navigation_base", "{}");
    let Ok(Success::Agent(AgentResult::NavigationBase(r))) = decode_result(&call, &json!({"base": base})).unwrap()
        else { panic!("navigation_base result") };
    assert_eq!((r.base.commit_id, r.base.generation), (Some(7), 3));
    assert!(decode_result(&call, &json!({"base": base, "path": "/x"})).is_err());
    let call = request(Endpoint::Agent, "navigate", &symbols.to_string());
    let page = json!({"base": base, "status": "no_match", "total": 0, "items": [], "next_offset": null});
    let Ok(Success::Agent(AgentResult::Navigate(v))) = decode_result(&call, &page).unwrap() else { panic!("navigate result") };
    assert_eq!(v, page);
}
