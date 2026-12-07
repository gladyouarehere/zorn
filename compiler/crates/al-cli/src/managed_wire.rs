//! Managed NDJSON v2 (DESIGN.md §8.5.1). The endpoint, not the frame, selects the role.

use std::collections::HashSet;
use std::fmt;
use std::io::{self, BufRead, Read, Write};
use std::str::FromStr;

use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value, json, value::RawValue};
use sha2::{Digest, Sha256};

use crate::managed_transfer::{Artifact, Chunk, Empty, GetChunk, NextOffset, PutChunk, PutStatus, Sealed, TransferId, TransferRef};
use crate::navigation_index::{self as navigation, QueryError};

pub const VERSION: u64 = 2;
/// Maximum request bytes before LF, also the maximum UTF-8 bytes of a canonical program.
pub const REQUEST_LINE_LIMIT: usize = 1 << 20;
pub const SOURCE_LIMIT: usize = 1 << 20;
/// Maximum response bytes including LF.
pub const RESPONSE_FRAME_LIMIT: usize = 16 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Endpoint {
    Agent,
    Operator,
}

/// Lowercase hexadecimal with exactly N ASCII digits.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct Hex<const N: usize>(String);

pub type Hash = Hex<64>;
pub type Nonce = Hex<32>;

impl<const N: usize> Hex<N> {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<const N: usize> TryFrom<String> for Hex<N> {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.len() == N
            && value
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            Ok(Self(value))
        } else {
            Err("expected a full-length lowercase hexadecimal string")
        }
    }
}

impl<const N: usize> FromStr for Hex<N> {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::try_from(value.to_owned())
    }
}

impl<const N: usize> fmt::Display for Hex<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

// Unlike Option's default deserialization, a present parameter must have the declared type.
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmptyParams {}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateParams {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub path: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub offset: Option<u64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub limit: Option<u64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub depth: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifyParams {
    pub base_commit: u64,
    pub base_ir_hash: Hash,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubmitParams {
    pub base_commit: u64,
    pub base_ir_hash: Hash,
    pub source: String,
    pub nonce: Nonce,
}

impl SubmitParams {
    pub fn proposal_id(&self, cell: &str) -> Hash {
        proposal_id(cell, self.base_commit, &self.base_ir_hash, &self.nonce, self.source.as_bytes())
            .expect("reading a proposal from memory cannot fail")
    }
}

/// Hash the canonical preimage without collecting the source. Callers must validate text
/// sources as UTF-8 before using the ID. Escapes are ASCII and cannot split a UTF-8 scalar.
pub fn proposal_id(cell: &str, base_commit: u64, base_ir_hash: &Hash, nonce: &Nonce,
    mut source: impl Read) -> io::Result<Hash>
{
    #[derive(Serialize)]
    struct Prefix<'a> {
        agentlang: &'static str,
        base_commit: u64,
        base_ir_hash: &'a Hash,
        cell: &'a str,
        nonce: &'a Nonce,
    }
    let mut prefix = serde_json::to_vec(&Prefix { agentlang: "proposal/v1", base_commit, base_ir_hash, cell, nonce })?;
    prefix.pop(); // append the last field in canonical key order
    let mut digest = Sha256::new();
    digest.update(prefix);
    digest.update(b",\"source\":\"");

    const HEX: &[u8] = b"0123456789abcdef";
    let mut buf = [0; 8192];
    loop {
        let n = match source.read(&mut buf) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if n == 0 { break; }
        let mut start = 0;
        for (i, &byte) in buf[..n].iter().enumerate() {
            let control;
            let escape = match byte {
                b'"' => br#"\""#.as_slice(),
                b'\\' => br"\\".as_slice(),
                8 => br"\b".as_slice(),
                9 => br"\t".as_slice(),
                10 => br"\n".as_slice(),
                12 => br"\f".as_slice(),
                13 => br"\r".as_slice(),
                0..=31 => {
                    control = [b'\\', b'u', b'0', b'0', HEX[usize::from(byte >> 4)], HEX[usize::from(byte & 15)]];
                    &control
                }
                _ => continue,
            };
            digest.update(&buf[start..i]);
            digest.update(escape);
            start = i + 1;
        }
        digest.update(&buf[start..n]);
    }
    digest.update(b"\"}");
    Ok(Hex(format!("{:x}", digest.finalize())))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposalParams {
    pub proposal_id: Hash,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RpcError {
    pub code: String,
    pub message: String,
    pub details: Map<String, Value>,
}

impl RpcError {
    pub fn with_reason(code: &str, message: &str, reason: &str) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            details: Map::from_iter([("reason".into(), json!(reason))]),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum Receipt {
    Pending {
        proposal_id: Hash,
    },
    Dispatching {
        proposal_id: Hash,
    },
    Committed {
        proposal_id: Hash,
        commit_id: u64,
        generation: u64,
    },
    Denied {
        proposal_id: Hash,
        error: RpcError,
    },
    Failed {
        proposal_id: Hash,
        error: RpcError,
    },
    NotCommitted {
        proposal_id: Hash,
        error: RpcError,
    },
}

impl Receipt {
    pub fn proposal_id(&self) -> &Hash {
        match self {
            Self::Pending { proposal_id }
            | Self::Dispatching { proposal_id }
            | Self::Committed { proposal_id, .. }
            | Self::Denied { proposal_id, .. }
            | Self::Failed { proposal_id, .. }
            | Self::NotCommitted { proposal_id, .. } => proposal_id,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceStatus {
    Starting,
    Ready,
    Recovering,
    CrashLoop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostStatus {
    Running,
    Paused,
    Parked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fault {
    pub kind: String,
    pub phase: String,
    pub tick: u64,
    #[serde(rename = "gen")]
    pub generation: u64,
    pub tainted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trap: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub site: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub function: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expr: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signal: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forced: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invariant_index: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invariant: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub validation: Option<FaultValidation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FaultValidation {
    pub valid: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkippedExec {
    pub seq: u64,
    #[serde(rename = "gen")]
    pub generation: Option<u64>,
    pub tick: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_truncated: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InspectResult {
    pub cell: String,
    pub status: ServiceStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_status: Option<HostStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_fault: Option<Fault>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub restored_tick: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped_exec: Option<Vec<SkippedExec>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ir_hash: Option<Hash>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state_type_hash: Option<Hash>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub granted: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceResult {
    pub text: String,
    pub ir_hash: Hash,
    pub commit_id: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateResult {
    #[serde(rename = "type")]
    pub type_name: String,
    pub type_hash: Hash,
    /// Keep declared field order and numeric spellings from the reflective walker (§8.7).
    pub value: Box<RawValue>,
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifyResult {
    pub ir_hash: Hash,
    pub added_caps: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    NotRequired,
    Pending,
    Approved,
    Denied,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewResult {
    pub source: String,
    pub cell: String,
    pub base_commit: u64,
    pub base_ir_hash: Hash,
    pub candidate_ir_hash: Hash,
    pub added_caps: Vec<String>,
    pub decision: Decision,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckpointResult {
    pub path: String,
    pub bytes: u64,
    pub tick: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResumeResult {
    pub status: HostStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestartResult {
    pub status: ServiceStatus,
}

/// The params of agent `navigate` (§8.8.3): exactly one complete §8.8 request, kept as the
/// received JSON text. Decoding checks the shape (schema, members, kinds, page bounds) before
/// anything is dispatched; the base is compared by the serving view under its mutation gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavigationRequest(String);

impl NavigationRequest {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for NavigationRequest {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = Box::<RawValue>::deserialize(d)?;
        let text = raw.get();
        // No live base is consulted here: any base of the right shape passes, and a stale one is
        // the serving view's refusal. A visual query is well formed and refused by authorization.
        let shape = navigation::Base { target: "-".into(), generation: 0, ir_hash: "0".repeat(64), commit_id: None };
        match navigation::precheck(text.as_bytes(), &shape) {
            Err(QueryError::Refused(r)) if r.code == "E_BAD_REQUEST" => {
                Err(serde::de::Error::custom("not a well-formed agentlang.navigation/v1 request"))
            }
            _ => Ok(Self(text.to_owned())),
        }
    }
}

impl Serialize for NavigationRequest {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let raw: &RawValue = serde_json::from_str(&self.0).map_err(serde::ser::Error::custom)?;
        raw.serialize(s)
    }
}

/// Agent `navigation_base {}`: the published §8.8 base of the stream's one cell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NavigationBaseResult {
    pub base: navigation::Base,
}

// Keep routing and the expected success shape together. An unlisted method never produces a call.
macro_rules! endpoint {
    ($method:ident, $result:ident, { $($name:literal => $variant:ident($params:ty) -> $output:ty),+ $(,)? }) => {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize)]
        #[serde(tag = "method", content = "params")]
        pub enum $method {
            $(#[serde(rename = $name)] $variant($params)),+
        }

        #[derive(Debug, Clone, Serialize)]
        #[serde(untagged)]
        pub enum $result {
            $($variant($output)),+
        }

        impl $method {
            fn decode(name: &str, params: &str) -> Result<Self, RpcError> {
                let invalid = |e: serde_json::Error| bad_request("invalid_params", &e.to_string());
                match name {
                    $($name => object(params).map(Self::$variant).map_err(invalid)),+,
                    _ => {
                        object::<UniqueKeys>(params).map_err(invalid)?;
                        Err(RpcError::with_reason("E_UNKNOWN_METHOD", "method is not available on this endpoint", "unknown_method"))
                    }
                }
            }

            fn decode_result(&self, json: &str) -> Result<$result, serde_json::Error> {
                match self {
                    $(Self::$variant(_) => object(json).map($result::$variant)),+
                }
            }
        }
    };
}

endpoint!(AgentMethod, AgentResult, {
    "inspect" => Inspect(EmptyParams) -> InspectResult,
    "source" => Source(EmptyParams) -> SourceResult,
    "state" => State(StateParams) -> StateResult,
    "verify" => Verify(VerifyParams) -> VerifyResult,
    "submit" => Submit(SubmitParams) -> Receipt,
    "proposal" => Proposal(ProposalParams) -> Receipt,
    "navigation_base" => NavigationBase(EmptyParams) -> NavigationBaseResult,
    "navigate" => Navigate(NavigationRequest) -> Value,
});

endpoint!(OperatorMethod, OperatorResult, {
    "review" => Review(ProposalParams) -> ReviewResult,
    "approve" => Approve(ProposalParams) -> Receipt,
    "deny" => Deny(ProposalParams) -> Receipt,
    "checkpoint" => Checkpoint(EmptyParams) -> CheckpointResult,
    "resume" => Resume(EmptyParams) -> ResumeResult,
    "restart" => Restart(EmptyParams) -> RestartResult,
});

// ---------------------------------------------------------------------------------------------
// Managed wire 3 (§8.5.1, "Managed wire 3 byte transfers (A87)"): the method tables of a
// negotiated public stream. Unchanged methods keep their wire 2 forms and roles.

pub const VERSION3: u64 = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchOpenParams {
    pub base_commit: u64,
    pub base_ir_hash: Hash,
    pub patch: Artifact,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubmitTransferParams {
    pub transfer_id: TransferId,
    pub nonce: Nonce,
}

/// The exact durable fields an operator approves on wire 3.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    pub proposal_id: Hash,
    pub base_commit: u64,
    pub base_ir_hash: Hash,
    pub patch: Artifact,
    pub candidate_ir_hash: Hash,
    pub added_caps: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApproveParams {
    pub approval: Approval,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceOpenResult {
    pub transfer_id: TransferId,
    pub artifact: Artifact,
    pub commit_id: u64,
    pub ir_hash: Hash,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransferOpened {
    pub transfer_id: TransferId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewOpenResult {
    pub transfer_id: TransferId,
    pub cell: String,
    pub approval: Approval,
    pub decision: Decision,
    pub receipt: Receipt,
}

/// Wire 3 `checkpoint {}`: never the private file path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckpointBriefResult {
    pub bytes: u64,
    pub tick: u64,
}

endpoint!(AgentMethod3, AgentResult3, {
    "inspect" => Inspect(EmptyParams) -> InspectResult,
    "state" => State(StateParams) -> StateResult,
    "proposal" => Proposal(ProposalParams) -> Receipt,
    "source_open" => SourceOpen(EmptyParams) -> SourceOpenResult,
    "patch_open" => PatchOpen(PatchOpenParams) -> TransferOpened,
    "verify" => Verify(TransferRef) -> VerifyResult,
    "submit" => Submit(SubmitTransferParams) -> Receipt,
    "get_chunk" => GetChunk(GetChunk) -> Chunk,
    "put_chunk" => PutChunk(PutChunk) -> NextOffset,
    "put_status" => PutStatus(TransferRef) -> PutStatus,
    "put_seal" => PutSeal(TransferRef) -> Sealed,
    "transfer_close" => TransferClose(TransferRef) -> Empty,
    "navigation_base" => NavigationBase(EmptyParams) -> NavigationBaseResult,
    "navigate" => Navigate(NavigationRequest) -> Value,
});

endpoint!(OperatorMethod3, OperatorResult3, {
    "review_open" => ReviewOpen(ProposalParams) -> ReviewOpenResult,
    "approve" => Approve(ApproveParams) -> Receipt,
    "deny" => Deny(ProposalParams) -> Receipt,
    "checkpoint" => Checkpoint(EmptyParams) -> CheckpointBriefResult,
    "resume" => Resume(EmptyParams) -> ResumeResult,
    "restart" => Restart(EmptyParams) -> RestartResult,
    "get_chunk" => GetChunk(GetChunk) -> Chunk,
    "put_chunk" => PutChunk(PutChunk) -> NextOffset,
    "put_status" => PutStatus(TransferRef) -> PutStatus,
    "put_seal" => PutSeal(TransferRef) -> Sealed,
    "transfer_close" => TransferClose(TransferRef) -> Empty,
});

/// A decoded wire 3 call; the endpoint selected the table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Method3 {
    Agent(AgentMethod3),
    Operator(OperatorMethod3),
}

#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum Success3 {
    Agent(AgentResult3),
    Operator(OperatorResult3),
}

pub type Reply3 = Result<Success3, RpcError>;

impl Method3 {
    /// Decode the params of a correlated wire 3 request (transport checks are the caller's).
    /// An error is the wire's refusal; nothing is dispatched.
    pub fn decode(endpoint: Endpoint, name: &str, params: &str) -> Result<Self, RpcError> {
        if params.len() > REQUEST_LINE_LIMIT {
            return Err(bad_request("invalid_line", "managed params exceed the request byte limit"));
        }
        match endpoint {
            Endpoint::Agent => AgentMethod3::decode(name, params).map(Method3::Agent),
            Endpoint::Operator => OperatorMethod3::decode(name, params).map(Method3::Operator),
        }
    }

    /// Accept only the success shape of this call.
    pub fn decode_result(&self, json: &str) -> Result<Success3, serde_json::Error> {
        match self {
            Method3::Agent(m) => m.decode_result(json).map(Success3::Agent),
            Method3::Operator(m) => m.decode_result(json).map(Success3::Operator),
        }
    }
}

/// A complete wire 3 reply frame; an over-budget result becomes `result_limit`.
pub fn encode_reply3(id: &str, reply: &Reply3) -> Result<Vec<u8>, WireError> {
    encode_versioned(VERSION3, id, reply)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Method {
    Agent(AgentMethod),
    Operator(OperatorMethod),
}

#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum Success {
    Agent(AgentResult),
    Operator(OperatorResult),
}

pub type Reply = Result<Success, RpcError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub id: String,
    pub method: Method,
}

#[derive(Debug)]
pub struct RequestError {
    /// Absent if there was no unambiguous transport ID to echo. Never dispatch a failed decode.
    pub id: Option<String>,
    pub error: RpcError,
}

#[derive(Debug)]
pub enum WireError {
    Io(io::Error),
    Json(serde_json::Error),
    Limit,
    Incomplete,
    InvalidLine,
    MismatchedReply,
}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => e.fmt(f),
            Self::Json(e) => e.fmt(f),
            Self::Limit => f.write_str("managed frame exceeds its byte limit"),
            Self::Incomplete => f.write_str("end of stream before frame terminator"),
            Self::InvalidLine => f.write_str("expected one UTF-8 JSON line"),
            Self::MismatchedReply => f.write_str("managed response does not match the request"),
        }
    }
}

impl std::error::Error for WireError {}

fn object<'de, T: Deserialize<'de>>(json: &'de str) -> Result<T, serde_json::Error> {
    if !json
        .trim_start_matches([' ', '\t', '\r', '\n'])
        .starts_with('{')
    {
        return Err(serde::de::Error::custom("expected a JSON object"));
    }
    serde_json::from_str(json)
}

// Unknown methods have no schema, but a malformed params object is still a bad request.
struct UniqueKeys;

impl<'de> Deserialize<'de> for UniqueKeys {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Keys;
        impl<'de> Visitor<'de> for Keys {
            type Value = UniqueKeys;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object with unique keys")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<UniqueKeys, A::Error> {
                let mut keys = HashSet::new();
                while let Some(key) = map.next_key::<String>()? {
                    if !keys.insert(key) {
                        return Err(serde::de::Error::custom("duplicate params key"));
                    }
                    map.next_value::<IgnoredAny>()?;
                }
                Ok(UniqueKeys)
            }
        }
        d.deserialize_map(Keys)
    }
}

fn bad_request(reason: &str, message: &str) -> RpcError {
    RpcError::with_reason("E_BAD_REQUEST", message, reason)
}

fn line_text(bytes: &[u8], limit: usize) -> Result<&str, WireError> {
    if bytes.len() > limit {
        return Err(WireError::Limit);
    }
    if bytes.contains(&b'\n') {
        return Err(WireError::InvalidLine);
    }
    std::str::from_utf8(bytes).map_err(|_| WireError::InvalidLine)
}

impl Request {
    /// Parse one request line without its LF. Use [`read_request_line`] on a stream.
    pub fn decode(endpoint: Endpoint, line: &[u8]) -> Result<Self, RequestError> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Envelope<'a> {
            v: u64,
            id: String,
            method: String,
            #[serde(borrow)]
            params: &'a RawValue,
        }
        #[derive(Deserialize)]
        struct Correlation {
            id: String,
        }
        let line = line_text(line, REQUEST_LINE_LIMIT).map_err(|e| RequestError {
            id: None,
            error: bad_request("invalid_line", &e.to_string()),
        })?;
        let env: Envelope<'_> = object(line).map_err(|e| RequestError {
            id: object::<Correlation>(line).ok().map(|c| c.id),
            error: bad_request("invalid_request", &e.to_string()),
        })?;
        if env.v != VERSION {
            return Err(RequestError {
                id: Some(env.id),
                error: bad_request("invalid_version", "expected managed protocol version 2"),
            });
        }
        Self::from_params(endpoint, env.id, &env.method, env.params.get())
    }

    /// Construct a request from a single params object (e.g. the CLI's stdin).
    /// [`Request::encode`] also checks the limit after adding the envelope and JSON escaping.
    pub fn from_params(
        endpoint: Endpoint,
        id: String,
        name: &str,
        params: &str,
    ) -> Result<Self, RequestError> {
        let method = if params.len() > REQUEST_LINE_LIMIT {
            Err(bad_request(
                "invalid_line",
                "managed params exceed the request byte limit",
            ))
        } else {
            match endpoint {
                Endpoint::Agent => AgentMethod::decode(name, params).map(Method::Agent),
                Endpoint::Operator => OperatorMethod::decode(name, params).map(Method::Operator),
            }
        };
        match method {
            Ok(method) => Ok(Self { id, method }),
            Err(error) => Err(RequestError {
                id: Some(id),
                error,
            }),
        }
    }

    /// Encode a complete request frame, including LF.
    pub fn encode(&self) -> Result<Vec<u8>, WireError> {
        #[derive(Serialize)]
        struct Envelope<'a, M> {
            v: u64,
            id: &'a str,
            #[serde(flatten)]
            method: &'a M,
        }
        let limit = REQUEST_LINE_LIMIT + 1;
        let v = VERSION;
        let id = &self.id;
        match &self.method {
            Method::Agent(method) => encode_frame(&Envelope { v, id, method }, limit),
            Method::Operator(method) => encode_frame(&Envelope { v, id, method }, limit),
        }
    }

    /// Accept only a correlated v2 reply with a valid payload for this call.
    pub fn decode_reply(&self, line: &[u8]) -> Result<Reply, WireError> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Envelope<'a> {
            v: u64,
            id: String,
            ok: bool,
            #[serde(borrow, default, deserialize_with = "present")]
            result: Option<&'a RawValue>,
            #[serde(borrow, default, deserialize_with = "present")]
            error: Option<&'a RawValue>,
        }
        let line = line_text(line, RESPONSE_FRAME_LIMIT - 1)?;
        let env: Envelope<'_> = object(line).map_err(WireError::Json)?;
        if env.v != VERSION || env.id != self.id {
            return Err(WireError::MismatchedReply);
        }
        match (env.ok, env.result, env.error) {
            (true, Some(result), None) => match &self.method {
                Method::Agent(m) => m.decode_result(result.get()).map(Success::Agent),
                Method::Operator(m) => m.decode_result(result.get()).map(Success::Operator),
            }
            .map(Ok)
            .map_err(WireError::Json),
            (false, None, Some(error)) => object(error.get()).map(Err).map_err(WireError::Json),
            _ => Err(WireError::MismatchedReply),
        }
    }
}

/// Serialize privately until the complete frame fits; never stream a partial result to a peer.
pub fn encode_reply(id: &str, reply: &Reply) -> Result<Vec<u8>, WireError> {
    encode_versioned(VERSION, id, reply)
}

fn encode_versioned<S: Serialize>(v: u64, id: &str, reply: &Result<S, RpcError>) -> Result<Vec<u8>, WireError> {
    #[derive(Serialize)]
    #[serde(rename_all = "snake_case")]
    enum Body<'a, S> {
        Result(&'a S),
        Error(&'a RpcError),
    }
    #[derive(Serialize)]
    struct Envelope<'a, S> {
        v: u64,
        id: &'a str,
        ok: bool,
        #[serde(flatten)]
        body: Body<'a, S>,
    }
    let encode = |body: Body<'_, S>| {
        encode_frame(
            &Envelope {
                v,
                id,
                ok: matches!(body, Body::Result(_)),
                body,
            },
            RESPONSE_FRAME_LIMIT,
        )
    };
    let body = match reply {
        Ok(result) => Body::Result(result),
        Err(error) => Body::Error(error),
    };
    match encode(body) {
        Err(WireError::Limit) => encode(Body::Error(&bad_request(
            "result_limit",
            "managed result exceeds the response byte limit",
        ))),
        frame => frame,
    }
}

fn append_bounded(bytes: &mut Vec<u8>, part: &[u8], limit: usize) -> bool {
    if part.len() > limit - bytes.len() {
        return false;
    }
    let len = bytes.len() + part.len();
    if len > bytes.capacity() {
        let capacity = len.max(bytes.capacity().saturating_mul(2)).min(limit);
        bytes.reserve_exact(capacity - bytes.len());
    }
    bytes.extend_from_slice(part);
    true
}

/// Encode one complete NDJSON record, counting the terminating LF against the byte limit.
pub fn encode_frame(value: &impl Serialize, limit: usize) -> Result<Vec<u8>, WireError> {
    struct Frame {
        bytes: Vec<u8>,
        limit: usize,
    }
    impl Write for Frame {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if bytes.len() >= self.limit - self.bytes.len() {
                return Err(io::ErrorKind::FileTooLarge.into());
            }
            if bytes.contains(&b'\n') {
                return Err(io::ErrorKind::InvalidData.into());
            }
            append_bounded(&mut self.bytes, bytes, self.limit);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut frame = Frame {
        bytes: Vec::new(),
        limit,
    };
    serde_json::to_writer(&mut frame, value).map_err(|e| match e.io_error_kind() {
        Some(io::ErrorKind::FileTooLarge) => WireError::Limit,
        Some(io::ErrorKind::InvalidData) => WireError::InvalidLine,
        _ => WireError::Json(e),
    })?;
    append_bounded(&mut frame.bytes, b"\n", limit);
    Ok(frame.bytes)
}

/// Read one request without LF, limiting allocation before accepting each buffered fragment.
/// A framing error is fatal to the stream; the caller must not try to dispatch its remainder.
pub fn read_request_line(reader: &mut impl BufRead) -> Result<Option<Vec<u8>>, WireError> {
    read_line(reader, REQUEST_LINE_LIMIT)
}

/// Read one reply without LF. EOF with buffered data is not a reply.
pub fn read_response_line(reader: &mut impl BufRead) -> Result<Option<Vec<u8>>, WireError> {
    read_line(reader, RESPONSE_FRAME_LIMIT - 1)
}

pub(crate) fn read_line(reader: &mut impl BufRead, limit: usize) -> Result<Option<Vec<u8>>, WireError> {
    let mut bytes = Vec::new();
    loop {
        let chunk = match reader.fill_buf() {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            other => other.map_err(WireError::Io)?,
        };
        if chunk.is_empty() {
            return if bytes.is_empty() {
                Ok(None)
            } else {
                Err(WireError::Incomplete)
            };
        }
        // No need to scan a long hostile buffer past the last permissible LF.
        let scan = &chunk[..chunk.len().min(limit - bytes.len() + 1)];
        if let Some(end) = scan.iter().position(|&b| b == b'\n') {
            append_bounded(&mut bytes, &scan[..end], limit);
            reader.consume(end + 1);
            return Ok(Some(bytes));
        }
        if !append_bounded(&mut bytes, scan, limit) {
            return Err(WireError::Limit);
        }
        let consumed = scan.len();
        reader.consume(consumed);
    }
}
