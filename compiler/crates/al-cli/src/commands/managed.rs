//! Source-only clients. Neither endpoint uses standalone process discovery.
use std::io::{self, BufReader, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::net::UnixStream;
use std::path::Path;

use al_cli::managed_transfer::{self as transfer, Artifact, Client, Kind, MoveError, NegotiateError, TransferId};
use al_cli::managed_wire::{self as wire, AgentMethod, AgentResult, EmptyParams, Endpoint, Hash,
    Method, OperatorMethod, OperatorResult, Receipt, Request, RpcError, Success as Reply};
use serde::de::DeserializeOwned;
use serde_json::{Value, json, value::RawValue};

use super::{Command, prepare, prepare_base};
use super::prepare_base::{LOCAL_STORAGE_BYTES, PATCH_FORMAT, PatchMetadata, SOURCE_FORMAT, local_limit};
use crate::args::{Args, Spec};
use crate::output::{EXIT_DIAGNOSTICS, EXIT_REFUSED, EXIT_TARGET, EXIT_USAGE, Failure, Outcome, Success};
use crate::pipeline::Scratch;

pub const MANAGED: Command = Command {
    name: "managed", summary: "send one params object from stdin to the delegated agent stream",
    spec: Spec { usage: "agentlang managed --fd FD [--wire 2|3] METHOD [--in FILE | --out FILE] --json", valued: &["--fd", "--wire", "--in", "--out"], flags: &[], positional: (1, 1) },
    run: |_, args| run(Endpoint::Agent, args),
};
pub const OPERATOR: Command = Command {
    name: "operator", summary: "send one params object from stdin to the operator socket",
    spec: Spec { usage: "agentlang operator --socket PATH [--wire 2|3] METHOD [--out FILE] --json", valued: &["--socket", "--wire", "--out"], flags: &[], positional: (1, 1) },
    run: |_, args| run(Endpoint::Operator, args),
};

fn transport(e: impl std::fmt::Display) -> Failure {
    Failure::transport(e.to_string(), json!({}))
}

fn delegated(fd: i32) -> io::Result<UnixStream> {
    // The argument may not be an open fd. Only take ownership of a successful duplicate.
    let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
    if copy < 0 { return Err(io::Error::last_os_error()); }
    let stream = unsafe { UnixStream::from_raw_fd(copy) };
    stream.peer_addr()?; // connected AF_UNIX, not a file, listener or TCP connection
    let mut kind: libc::c_int = 0;
    let mut size = size_of_val(&kind) as libc::socklen_t;
    if unsafe { libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_TYPE,
        (&raw mut kind).cast(), &mut size) } < 0 { return Err(io::Error::last_os_error()); }
    if kind != libc::SOCK_STREAM { return Err(io::Error::other("expected a Unix stream socket")); }
    Ok(stream)
}

fn service_error(error: RpcError) -> Failure {
    let exit = if error.code == "E_TRANSPORT" { EXIT_TARGET }
        else if error.details.get("diagnostics").and_then(Value::as_array)
            .is_some_and(|ds| ds.iter().any(|d| d["severity"] == "error")) { EXIT_DIAGNOSTICS }
        else { EXIT_REFUSED };
    Failure::new(exit, error.code, error.message, Value::Object(error.details))
}

fn check_error_proposal(error: &RpcError, expected: Option<&Hash>) -> Result<(), Failure> {
    if let Some(id) = expected
        && let Some(reply_id) = error.details.get("proposal_id")
        && reply_id.as_str() != Some(id.as_str()) {
        return Err(transport("error for a different proposal"));
    }
    Ok(())
}

fn exchange(io: &mut BufReader<UnixStream>, req: &Request, frame: &[u8]) -> Result<wire::Reply, Failure> {
    io.get_mut().write_all(frame).map_err(transport)?;
    let line = wire::read_response_line(io).map_err(transport)?.ok_or_else(|| transport("EOF before reply"))?;
    req.decode_reply(&line).map_err(transport)
}

fn run(endpoint: Endpoint, args: &Args) -> Outcome {
    let usage = |msg| Failure::usage(msg, args.usage);
    let flag = match endpoint { Endpoint::Agent => "--fd", Endpoint::Operator => "--socket" };
    for (name, value) in &args.ordered {
        if value.as_deref().is_none_or(str::is_empty) || args.ordered.iter().filter(|(key, _)| key == name).count() > 1 {
            return Err(usage(format!("specify one nonempty value for {name}")));
        }
    }
    let addr = args.get(flag).ok_or_else(|| usage(format!("specify {flag} exactly once")))?;
    let streaming = match args.get("--wire") {
        None | Some("2") => false,
        Some("3") => true,
        _ => return Err(usage("--wire needs version 2 or 3".into())),
    };
    if !streaming && (args.has("--in") || args.has("--out")) {
        return Err(usage("file transfers require --wire 3".into()));
    }
    let fd = if endpoint == Endpoint::Agent {
        Some(addr.parse::<i32>().ok().filter(|n| *n > 2)
            .ok_or_else(|| usage("expected an inherited fd above stderr".into()))?)
    } else { None };
    let mut params = String::new();
    io::stdin().lock().take(wire::REQUEST_LINE_LIMIT as u64 + 1).read_to_string(&mut params)
        .map_err(|e| usage(e.to_string()))?;
    if params.len() > wire::REQUEST_LINE_LIMIT {
        return Err(usage("managed params exceed the request byte limit".into()));
    }
    let connect = || match fd {
        Some(fd) => delegated(fd),
        None => UnixStream::connect(addr),
    }.map_err(transport);
    if streaming {
        return streaming_run(endpoint, args, &params, connect);
    }
    let id = std::process::id().to_string();
    let req = Request::from_params(endpoint, id, &args.pos[0], &params).map_err(|e| usage(e.error.message))?;
    let frame = req.encode().map_err(|e| usage(e.to_string()))?;
    let mut io = BufReader::new(connect()?);
    let expected = match &req.method {
        Method::Agent(AgentMethod::Submit(p)) => {
            let inspect = Request { id: format!("{}-inspect", req.id), method: Method::Agent(AgentMethod::Inspect(EmptyParams {})) };
            let reply = exchange(&mut io, &inspect, &inspect.encode().map_err(transport)?)
                .and_then(|r| r.map_err(service_error)).map_err(|mut f| {
                    f.message = format!("submit was not sent: preliminary inspect failed: {}", f.message);
                    f
                })?;
            let Reply::Agent(AgentResult::Inspect(info)) = reply
                else { unreachable!("decode_reply validates the result against the request") };
            Some(p.proposal_id(&info.cell))
        }
        Method::Agent(AgentMethod::Proposal(p)) | Method::Operator(OperatorMethod::Approve(p) | OperatorMethod::Deny(p))
            => Some(p.proposal_id.clone()),
        _ => None,
    };
    exchange(&mut io, &req, &frame)
        .and_then(|reply| outcome(reply, expected.as_ref()))
        .map_err(|mut f| {
            if f.code == "E_TRANSPORT" {
                let guidance = match &req.method {
                    Method::Agent(AgentMethod::Submit(_)) =>
                        "; use managed proposal to look up this ID (on a fresh delegated channel if the stream was lost or corrupted); keep the original params and nonce",
                    Method::Agent(AgentMethod::Proposal(_)) =>
                        "; repeat the lookup on a fresh delegated channel if the stream was lost or corrupted",
                    Method::Operator(OperatorMethod::Approve(_) | OperatorMethod::Deny(_)) =>
                        "; check this proposal's receipt before making another decision",
                    Method::Operator(OperatorMethod::Checkpoint(_) | OperatorMethod::Resume(_)) =>
                        "; inspect the service before repeating this operation",
                    _ => "",
                };
                f.message.push_str(guidance);
            }
            if let Some(id) = expected { f = f.with_detail("proposal_id", json!(id)); }
            f
        })
}

fn outcome(reply: wire::Reply, expected: Option<&Hash>) -> Outcome {
    let mut reply = match reply {
        Ok(reply) => reply,
        Err(error) => {
            check_error_proposal(&error, expected)?;
            return Err(service_error(error));
        }
    };
    match &reply {
        Reply::Agent(AgentResult::Proposal(r) | AgentResult::Submit(r)) |
        Reply::Operator(OperatorResult::Approve(r) | OperatorResult::Deny(r)) => {
            validate_receipt(r, expected, matches!(reply, Reply::Agent(AgentResult::Proposal(_))))?;
        }
        _ => (),
    }
    // Do not reorder or reparse the reflective walker's typed value.
    let raw = match &mut reply {
        Reply::Agent(AgentResult::State(s)) => Some(std::mem::take(&mut s.value)),
        _ => None,
    };
    let result = serde_json::to_value(reply).map_err(transport)?;
    Ok(Success { result, human: None, verbatim: false, kept: Vec::new(), exit: crate::output::EXIT_OK }.keeping("value", raw))
}

fn validate_receipt(receipt: &Receipt, expected: Option<&Hash>, lookup: bool) -> Result<(), Failure> {
    if expected != Some(receipt.proposal_id()) {
        return Err(transport("receipt for a different proposal"));
    }
    if let Receipt::Denied { error, .. } | Receipt::Failed { error, .. } | Receipt::NotCommitted { error, .. } = receipt {
        check_error_proposal(error, expected)?;
        if !lookup {
            return Err(service_error(error.clone()));
        }
    }
    Ok(())
}

type Link = Client<UnixStream>;

fn streaming_run(endpoint: Endpoint, args: &Args, params: &str, connect: impl FnOnce() -> Result<UnixStream, Failure>) -> Outcome {
    let usage = |msg| Failure::usage(msg, args.usage);
    let name = args.pos[0].as_str();
    let open = || -> Result<Link, Failure> {
        Client::negotiate(connect()?, wire::RESPONSE_FRAME_LIMIT).map_err(|e| match e {
            NegotiateError::Io(e) => transport(e),
            NegotiateError::Unsupported(e) if e.code == "E_UNKNOWN_METHOD" => Failure::new(EXIT_REFUSED,
                "E_PROTOCOL_VERSION", "peer supports managed wire 2 only", json!({"supported": [2]})),
            NegotiateError::Unsupported(e) => service_error(e),
        })
    };
    match (endpoint, name, args.get("--in"), args.get("--out")) {
        (Endpoint::Agent, "source", None, Some(path)) => {
            prepare_base::object::<EmptyParams>(params).map_err(|e| usage(e.to_string()))?;
            download_source(&mut open()?, Path::new(path))
        }
        (Endpoint::Operator, "review", None, Some(path)) => {
            let req: wire::ProposalParams = prepare_base::object(params).map_err(|e| usage(e.to_string()))?;
            download_review(&mut open()?, &req.proposal_id, Path::new(path))
        }
        (Endpoint::Agent, "verify" | "submit", Some(path), None) => {
            let metadata: PatchMetadata = prepare_base::object(params).or_else(|_| {
                let result = prepare_base::envelope(params, "prepare", false).map_err(serde::de::Error::custom)?;
                prepare_base::object(result.get())
            }).map_err(|e| usage(e.to_string()))?;
            if metadata.format != PATCH_FORMAT {
                return Err(usage("unexpected patch metadata format".into()));
            }
            if name == "submit" && metadata.nonce.is_none() {
                return Err(usage("submit requires the persisted patch nonce".into()));
            }
            upload(Path::new(path), metadata, name == "submit", open)
        }
        (Endpoint::Agent, "inspect" | "state" | "proposal" | "navigation_base" | "navigate", None, None)
        | (Endpoint::Operator, "approve" | "deny" | "checkpoint" | "resume" | "restart", None, None) => {
            let method = wire::Method3::decode(endpoint, name, params).map_err(|e| usage(e.message))?;
            let params: Value = serde_json::from_str(params).map_err(|e| usage(e.to_string()))?;
            if name == "approve" && !params["approval"].is_object() {
                return Err(usage("expected an approval object".into()));
            }
            simple3(&mut open()?, name, &method, params)
        }
        _ => Err(usage("invalid managed wire 3 method or file options for this endpoint".into())),
    }
}

/// Preserve reply validation before interpreting an error as a refusal for this proposal.
fn checked<T>(reply: io::Result<Result<T, RpcError>>, expected: Option<&Hash>) -> Result<T, Failure> {
    match reply.map_err(transport)? {
        Ok(result) => Ok(result),
        Err(error) => {
            check_error_proposal(&error, expected)?;
            Err(service_error(error))
        }
    }
}

fn call<T: DeserializeOwned>(link: &mut Link, method: &str, params: Value) -> Result<T, Failure> {
    checked(link.call_object(method, params), None)
}

fn close_transfer(link: &mut Link, id: &TransferId) {
    if link.connected() {
        let _: Result<transfer::Empty, _> = call(link, "transfer_close", json!({"transfer_id": id}));
    }
}

fn download_source(link: &mut Link, output: &Path) -> Outcome {
    let opened: wire::SourceOpenResult = call(link, "source_open", json!({}))?;
    let result = download(link, &opened.transfer_id, &opened.artifact, output).map(|()| {
        json!({"format": SOURCE_FORMAT, "commit_id": opened.commit_id,
            "ir_hash": opened.ir_hash, "artifact": opened.artifact})
    });
    close_transfer(link, &opened.transfer_id);
    let result = result?;
    let text = result.to_string();
    Ok(Success::with_human(result, text))
}

fn download_review(link: &mut Link, expected: &Hash, output: &Path) -> Outcome {
    let opened: wire::ReviewOpenResult = call(link, "review_open", json!({"proposal_id": expected}))?;
    let result = (|| {
        if &opened.approval.proposal_id != expected {
            return Err(transport("review for a different proposal"));
        }
        validate_receipt(&opened.receipt, Some(expected), true)?;
        download(link, &opened.transfer_id, &opened.approval.patch, output)?;
        Ok(json!({"cell": opened.cell, "approval": opened.approval,
            "decision": opened.decision, "receipt": opened.receipt}))
    })();
    close_transfer(link, &opened.transfer_id);
    let result = result?;
    let text = result.to_string();
    Ok(Success::with_human(result, text))
}

fn download(link: &mut Link, id: &TransferId, artifact: &Artifact, output: &Path) -> Result<(), Failure> {
    if artifact.length > LOCAL_STORAGE_BYTES {
        return Err(local_limit("storage", LOCAL_STORAGE_BYTES));
    }
    let (_staging, path, file) = prepare::private_output(output)?;
    transfer::receive_file(link, id, artifact, Kind::Text, &file).map_err(|e| match e {
        MoveError::Io(e) if link.connected() => prepare::local_file_error(output, "stage", &e),
        MoveError::Invalid(e) if e.0.code == "E_STORE_WRITE" =>
            Failure::io(output, "read staged download", &io::Error::other(e.0.message)),
        e => movement(e),
    })?;
    prepare::publish(&path, output)
}

fn movement(error: MoveError) -> Failure {
    match error {
        MoveError::Io(e) => transport(e),
        MoveError::Invalid(e) => service_error(e.into()),
        MoveError::Refused(e) => service_error(e),
    }
}

fn upload(path: &Path, meta: PatchMetadata, submit: bool, open: impl FnOnce() -> Result<Link, Failure>) -> Outcome {
    let staging = Scratch::new("handoff")?;
    let file = transfer::snapshot_local(path, &staging.0.join("patch"), LOCAL_STORAGE_BYTES)
        .map_err(|e| prepare::local_file_error(path, "stage", &e))?;
    transfer::validate_file(&file, &meta.patch, Kind::Text).map_err(|e| {
        let mut f = service_error(e.into());
        if f.code == "E_TRANSFER_INVALID" { f.exit = EXIT_USAGE; }
        if f.code == "E_STORE_WRITE" {
            return Failure::io(path, "read staged patch", &io::Error::other(f.message));
        }
        f
    })?;
    let mut link = open()?;
    let handle: wire::TransferOpened = call(&mut link, "patch_open", json!({
        "base_commit": meta.base_commit, "base_ir_hash": meta.base_ir_hash, "patch": meta.patch,
    }))?;
    let id = &handle.transfer_id;
    let result = (|| {
        transfer::send_file(&mut link, id, &file, &meta.patch).map_err(movement)?;
        if !submit {
            let result: wire::VerifyResult = call(&mut link, "verify", json!({"transfer_id": id}))?;
            return success(result, None);
        }
        let nonce = meta.nonce.expect("submit nonce checked before opening");
        let info: wire::InspectResult = call(&mut link, "inspect", json!({}))?;
        let expected = wire::proposal_id(&info.cell, meta.base_commit, &meta.base_ir_hash, &nonce, &file)
            .map_err(|e| Failure::io(path, "read staged patch", &e))?;
        let reply = checked(link.call_object("submit", json!({"transfer_id": id, "nonce": nonce})), Some(&expected))
            .and_then(|r: Receipt| {
                validate_receipt(&r, Some(&expected), false)?;
                success(r, None)
            });
        proposal_outcome(reply, &expected, "; query managed proposal on a fresh delegated channel and retain the original patch, params and nonce")
    })();
    close_transfer(&mut link, id);
    result
}

fn proposal_outcome(result: Outcome, expected: &Hash, guidance: &str) -> Outcome {
    result.map_err(|mut f| {
        if f.code == "E_TRANSPORT" {
            f.message.push_str(guidance);
        }
        f.with_detail("proposal_id", json!(expected))
    })
}

fn success(value: impl serde::Serialize, raw: Option<Box<RawValue>>) -> Outcome {
    let result = serde_json::to_value(value).map_err(transport)?;
    Ok(Success { result, human: None, verbatim: false, kept: Vec::new(), exit: crate::output::EXIT_OK }.keeping("value", raw))
}

fn simple3(link: &mut Link, name: &str, method: &wire::Method3, params: Value) -> Outcome {
    use wire::{AgentMethod3 as Agent, AgentResult3, Method3, OperatorMethod3 as Operator, OperatorResult3, Success3};

    let expected = match method {
        Method3::Agent(Agent::Proposal(p)) | Method3::Operator(Operator::Deny(p)) => Some(&p.proposal_id),
        Method3::Operator(Operator::Approve(p)) => Some(&p.approval.proposal_id),
        _ => None,
    };
    let result = (|| {
        let response: Box<RawValue> = checked(link.call_object(name, params), expected)?;
        let mut reply = method.decode_result(response.get()).map_err(transport)?;
        match &reply {
            Success3::Agent(AgentResult3::Proposal(r)) |
            Success3::Operator(OperatorResult3::Approve(r) | OperatorResult3::Deny(r)) => {
                validate_receipt(r, expected, name == "proposal")?;
            }
            _ => {}
        }
        let raw = match &mut reply {
            Success3::Agent(AgentResult3::State(s)) => Some(std::mem::take(&mut s.value)),
            _ => None,
        };
        success(reply, raw)
    })();
    if let Some(id) = expected {
        let guidance = if name == "proposal" { "; repeat the lookup on a fresh delegated channel" }
            else { "; check this proposal's receipt before making another decision" };
        proposal_outcome(result, id, guidance)
    } else {
        result.map_err(|mut f| {
            if f.code == "E_TRANSPORT" && matches!(name, "checkpoint" | "resume" | "restart") {
                f.message.push_str("; inspect the service before repeating this operation");
            }
            f
        })
    }
}
