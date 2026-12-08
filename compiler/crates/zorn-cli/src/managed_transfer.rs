//! Managed wire 3 byte transfers (DESIGN.md §8.5.1, "Managed wire 3 byte transfers (A87)").
//!
//! The shared pieces of every negotiated wire 3 link: the negotiation handshake, v3 framing,
//! artifact descriptors, the chunk codec (strict RFC 4648 base64), staged uploads with the
//! accepted-prefix rules, pinned downloads, whole-object validation with a UTF-8 decoder that
//! carries state across chunks, and client helpers that move a local file through bounded
//! `put_chunk`/`get_chunk` calls. Private peers (host, build worker) and the public endpoints use
//! the same verbs; only the methods around them differ.
//!
//! Nothing here allocates a buffer sized from peer metadata: a chunk is at most [`CHUNK_MAX`]
//! bytes and every declared length is checked with subtraction before addition.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json, value::RawValue};
use sha2::{Digest, Sha256};

use crate::managed_wire::{Hash, Hex, RpcError, WireError, encode_frame, read_line};

/// The streaming protocol version.
pub const WIRE3: u64 = 3;
/// Largest decoded chunk.
pub const CHUNK_MAX: u64 = 65536;
/// Longest canonical base64 text of one chunk.
pub const CHUNK_TEXT_MAX: usize = 4 * (CHUNK_MAX as usize).div_ceil(3);
/// Request bytes before LF on every managed link.
pub const REQUEST_LIMIT: usize = 1 << 20;

pub type TransferId = Hex<32>;

/// `{"length":N,"sha256":H}` of an entire decoded byte sequence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Artifact {
    pub length: u64,
    pub sha256: Hash,
}

impl<'de> Deserialize<'de> for Artifact {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Descriptor;

        impl<'de> serde::de::Visitor<'de> for Descriptor {
            type Value = Artifact;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an artifact descriptor object")
            }

            fn visit_map<M: serde::de::MapAccess<'de>>(self, map: M) -> Result<Artifact, M::Error> {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Fields { length: u64, sha256: Hash }

                let fields = Fields::deserialize(serde::de::value::MapAccessDeserializer::new(map))?;
                Ok(Artifact { length: fields.length, sha256: fields.sha256 })
            }
        }

        d.deserialize_map(Descriptor)
    }
}

impl Artifact {
    pub fn of(bytes: &[u8]) -> Artifact {
        Artifact { length: bytes.len() as u64, sha256: digest(bytes) }
    }

    /// Descriptor of a whole regular file, read once with a bounded buffer.
    pub fn of_file(file: &File) -> io::Result<Artifact> {
        let mut hasher = Sha256::new();
        let mut length = 0u64;
        let mut buf = vec![0u8; CHUNK_MAX as usize];
        loop {
            let n = file.read_at(&mut buf, length)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            length += n as u64;
        }
        Ok(Artifact { length, sha256: hex_digest(hasher) })
    }
}

/// Text objects (source, seed, patch) must be strict UTF-8; native code is binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    Binary,
}

pub fn digest(bytes: &[u8]) -> Hash {
    hex_digest(Sha256::new_with_prefix(bytes))
}

fn hex_digest(hasher: Sha256) -> Hash {
    format!("{:x}", hasher.finalize()).parse().expect("SHA-256 hex")
}

/// A fresh unguessable transfer ID from the kernel CSPRNG.
pub fn new_transfer_id() -> io::Result<TransferId> {
    let mut bytes = [0u8; 16];
    let mut filled = 0;
    while filled < bytes.len() {
        // SAFETY: valid buffer and length.
        let n = unsafe { libc::getrandom(bytes[filled..].as_mut_ptr().cast(), bytes.len() - filled, 0) };
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        filled += n as usize;
    }
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect::<String>().parse().expect("32 hex digits"))
}

// ---------------------------------------------------------------------------------------------
// Structured transfer errors.

/// A transfer refusal with the stable details of the §8.5.1 error table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferError(pub RpcError);

impl TransferError {
    fn new(code: &str, message: &str, details: Value) -> Self {
        let Value::Object(details) = details else { unreachable!("details are objects") };
        TransferError(RpcError { code: code.into(), message: message.into(), details })
    }

    pub fn state(reason: &str, next_offset: Option<u64>) -> Self {
        let mut d = Map::new();
        d.insert("reason".into(), reason.into());
        if let Some(n) = next_offset {
            d.insert("next_offset".into(), n.into());
        }
        Self::new("E_TRANSFER_STATE", &format!("transfer state refuses the operation: {reason}"), Value::Object(d))
    }

    pub fn invalid(reason: &str) -> Self {
        Self::new("E_TRANSFER_INVALID", &format!("transfer bytes are invalid: {reason}"), json!({"reason": reason}))
    }

    pub fn limit(resource: &str, limit: u64) -> Self {
        Self::new("E_TRANSFER_LIMIT", &format!("transfer budget exhausted: {resource}"),
            json!({"resource": resource, "limit": limit}))
    }

    pub fn store(e: &io::Error) -> Self {
        Self::new("E_STORE_WRITE", &format!("transfer staging failed: {e}"), json!({}))
    }

    pub fn unknown() -> Self {
        Self::state("unknown_transfer", None)
    }

    pub fn reason(&self) -> Option<&str> {
        self.0.details.get("reason").and_then(Value::as_str)
    }
}

impl fmt::Display for TransferError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.0.code, self.0.message)
    }
}

impl std::error::Error for TransferError {}

impl From<TransferError> for RpcError {
    fn from(e: TransferError) -> RpcError {
        e.0
    }
}

// ---------------------------------------------------------------------------------------------
// Chunks and base64.

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(4 * bytes.len().div_ceil(3));
    for group in bytes.chunks(3) {
        let b = [group[0], *group.get(1).unwrap_or(&0), *group.get(2).unwrap_or(&0)];
        let n = u32::from(b[0]) << 16 | u32::from(b[1]) << 8 | u32::from(b[2]);
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            out.push(if i <= group.len() { ALPHABET[(n >> shift & 63) as usize] as char } else { '=' });
        }
    }
    out
}

/// Strict RFC 4648 standard base64: required padding, canonical zero pad bits, no whitespace.
pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let text = text.as_bytes();
    if text.len() % 4 != 0 {
        return None;
    }
    let value = |c: u8| ALPHABET.iter().position(|&a| a == c).map(|v| v as u32);
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let groups = text.len() / 4;
    for (g, quad) in text.chunks(4).enumerate() {
        let pad = quad.iter().rev().take_while(|&&c| c == b'=').count();
        if pad > 2 || (pad > 0 && g + 1 != groups) {
            return None;
        }
        let mut n = 0u32;
        for &c in &quad[..4 - pad] {
            n = n << 6 | value(c)?;
        }
        n <<= 6 * pad as u32;
        let bytes = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
        let keep = 3 - pad;
        // Canonical: the bits that padding drops must be zero.
        if bytes[keep..].iter().any(|&b| b != 0) {
            return None;
        }
        out.extend_from_slice(&bytes[..keep]);
    }
    Some(out)
}

/// `{"offset":O,"length":N,"sha256":H,"data":B}`, exactly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chunk {
    pub offset: u64,
    pub length: u64,
    pub sha256: Hash,
    pub data: String,
}

impl Chunk {
    pub fn new(offset: u64, bytes: &[u8]) -> Chunk {
        Chunk { offset, length: bytes.len() as u64, sha256: digest(bytes), data: base64_encode(bytes) }
    }

    /// Check base64, decoded length and chunk digest, in that order, before any write.
    pub fn decode(&self) -> Result<Vec<u8>, TransferError> {
        if self.length == 0 || self.length > CHUNK_MAX || self.data.len() > CHUNK_TEXT_MAX {
            return Err(TransferError::invalid("length"));
        }
        let bytes = base64_decode(&self.data).ok_or_else(|| TransferError::invalid("encoding"))?;
        if bytes.len() as u64 != self.length {
            return Err(TransferError::invalid("length"));
        }
        if digest(&bytes) != self.sha256 {
            return Err(TransferError::invalid("digest"));
        }
        Ok(bytes)
    }
}

/// An incremental strict UTF-8 validator that carries a split scalar across chunks.
#[derive(Debug, Default, Clone)]
pub struct Utf8Stream {
    carry: Vec<u8>,
    bad: bool,
}

impl Utf8Stream {
    pub fn feed(&mut self, mut bytes: &[u8]) {
        if self.bad {
            return;
        }
        if !self.carry.is_empty() {
            let need = utf8_width(self.carry[0]).unwrap_or(0);
            let take = (need - self.carry.len()).min(bytes.len());
            self.carry.extend_from_slice(&bytes[..take]);
            bytes = &bytes[take..];
            if self.carry.len() < need {
                // A continuation byte must still be one; check the partial prefix now.
                if std::str::from_utf8(&self.carry).err().is_some_and(|e| e.error_len().is_some()) {
                    self.bad = true;
                }
                return;
            }
            if std::str::from_utf8(&self.carry).is_err() {
                self.bad = true;
                return;
            }
            self.carry.clear();
        }
        match std::str::from_utf8(bytes) {
            Ok(_) => {}
            Err(e) if e.error_len().is_none() => self.carry.extend_from_slice(&bytes[e.valid_up_to()..]),
            Err(_) => self.bad = true,
        }
    }

    pub fn finish(&self) -> bool {
        !self.bad && self.carry.is_empty()
    }
}

fn utf8_width(lead: u8) -> Option<usize> {
    match lead {
        0xc2..=0xdf => Some(2),
        0xe0..=0xef => Some(3),
        0xf0..=0xf4 => Some(4),
        _ => None,
    }
}

/// Whole-object check in the specified order: length, digest, then text encoding.
pub fn validate_file(file: &File, expected: &Artifact, kind: Kind) -> Result<(), TransferError> {
    let mut hasher = Sha256::new();
    let mut utf8 = Utf8Stream::default();
    let mut length = 0u64;
    let mut buf = vec![0u8; CHUNK_MAX as usize];
    loop {
        let n = file.read_at(&mut buf, length).map_err(|e| TransferError::store(&e))?;
        if n == 0 {
            break;
        }
        length += n as u64;
        if length > expected.length {
            return Err(TransferError::invalid("length"));
        }
        hasher.update(&buf[..n]);
        if kind == Kind::Text {
            utf8.feed(&buf[..n]);
        }
    }
    if length != expected.length {
        return Err(TransferError::invalid("length"));
    }
    if hex_digest(hasher) != expected.sha256 {
        return Err(TransferError::invalid("digest"));
    }
    if kind == Kind::Text && !utf8.finish() {
        return Err(TransferError::invalid("utf8"));
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Receiver side: staged uploads and pinned downloads.

fn private_file(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
}

/// One upload staged in a private regular file. The declared length was reserved by the issuer
/// before this object exists. Dropping an unsealed upload removes its staging.
#[derive(Debug)]
pub struct Upload {
    file: File,
    path: PathBuf,
    declared: Artifact,
    kind: Kind,
    next: u64,
    sealed: bool,
    keep: bool,
}

impl Upload {
    /// `path` must not exist; it is created `0600` without following links.
    pub fn create(path: &Path, declared: Artifact, kind: Kind) -> io::Result<Upload> {
        let file = private_file(path)?;
        Ok(Upload { file, path: path.to_owned(), declared, kind, next: 0, sealed: false, keep: false })
    }

    pub fn declared(&self) -> &Artifact {
        &self.declared
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn status(&self) -> (u64, bool) {
        (self.next, self.sealed)
    }

    /// `put_chunk`: returns the accepted prefix length, also after an identical duplicate.
    pub fn put(&mut self, chunk: &Chunk) -> Result<u64, TransferError> {
        if self.sealed {
            return Err(TransferError::state("sealed", None));
        }
        let bytes = chunk.decode()?;
        let range = || TransferError::state("range", Some(self.next));
        let len = bytes.len() as u64;
        if chunk.offset > self.declared.length || len > self.declared.length - chunk.offset {
            return Err(range());
        }
        let end = chunk.offset + len;
        if chunk.offset == self.next {
            if let Err(e) = self.file.write_all_at(&bytes, chunk.offset) {
                // Keep the previous prefix intact.
                let _ = self.file.set_len(self.next);
                return Err(TransferError::store(&e));
            }
            self.next = end;
            return Ok(self.next);
        }
        if chunk.offset > self.next || end > self.next {
            return Err(range());
        }
        let mut staged = vec![0u8; bytes.len()];
        self.file.read_exact_at(&mut staged, chunk.offset).map_err(|e| TransferError::store(&e))?;
        if staged != bytes {
            return Err(TransferError::state("conflict", Some(self.next)));
        }
        Ok(self.next)
    }

    /// `put_seal`. A failed whole-object check discards the upload (`Err` with `discarded`).
    pub fn seal(&mut self) -> Result<Artifact, (TransferError, bool)> {
        if self.sealed {
            return Ok(self.declared.clone());
        }
        if self.next != self.declared.length {
            return Err((TransferError::state("incomplete", Some(self.next)), false));
        }
        self.file.sync_all().map_err(|e| (TransferError::store(&e), false))?;
        validate_file(&self.file, &self.declared, self.kind).map_err(|e| (e, true))?;
        self.sealed = true;
        Ok(self.declared.clone())
    }

    /// The sealed, immutable object. Fails before seal.
    pub fn sealed_file(&self) -> Option<&File> {
        self.sealed.then_some(&self.file)
    }

    /// Keep the staging file after drop (the caller has taken ownership of the sealed object).
    pub fn persist(mut self) -> PathBuf {
        self.keep = true;
        self.path.clone()
    }
}

impl Drop for Upload {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// A pinned immutable object served by `get_chunk`.
#[derive(Debug)]
pub struct Download {
    file: File,
    artifact: Artifact,
}

impl Download {
    /// Pin an already private, immutable file and compute its descriptor.
    pub fn pin(file: File) -> io::Result<Download> {
        let artifact = Artifact::of_file(&file)?;
        Ok(Download { file, artifact })
    }

    /// Pin bytes by writing them to a new private file at `path` (unlinked immediately: the
    /// open descriptor keeps the snapshot alive and nothing else can name it).
    pub fn pin_bytes(path: &Path, bytes: &[u8]) -> io::Result<Download> {
        let file = private_file(path)?;
        let written = file.write_all_at(bytes, 0).and_then(|_| file.sync_all());
        let _ = fs::remove_file(path);
        written?;
        Ok(Download { file, artifact: Artifact::of(bytes) })
    }

    pub fn artifact(&self) -> &Artifact {
        &self.artifact
    }

    pub fn file(&self) -> &File {
        &self.file
    }

    /// `get_chunk`: the exact requested slice, repeatable and in any order.
    pub fn get(&self, offset: u64, length: u64) -> Result<Chunk, TransferError> {
        if length == 0 || length > CHUNK_MAX || offset > self.artifact.length || length > self.artifact.length - offset {
            return Err(TransferError::state("range", None));
        }
        let mut bytes = vec![0u8; length as usize];
        self.file.read_exact_at(&mut bytes, offset).map_err(|e| TransferError::store(&e))?;
        Ok(Chunk::new(offset, &bytes))
    }
}

// ---------------------------------------------------------------------------------------------
// Shared verb parameters.

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GetChunk {
    pub transfer_id: TransferId,
    pub offset: u64,
    pub length: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PutChunk {
    pub transfer_id: TransferId,
    pub chunk: Chunk,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TransferRef {
    pub transfer_id: TransferId,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NextOffset {
    pub next_offset: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PutStatus {
    pub next_offset: u64,
    pub sealed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Sealed {
    pub artifact: Artifact,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Empty {}

// ---------------------------------------------------------------------------------------------
// v3 framing.

/// A valid wire 3 transport ID: 1-128 ASCII characters from `[A-Za-z0-9._-]`.
pub fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn protocol_error(supported: &[u64]) -> RpcError {
    RpcError {
        code: "E_PROTOCOL_VERSION".into(),
        message: "unsupported or out-of-phase managed protocol version".into(),
        details: Map::from_iter([("supported".into(), json!(supported))]),
    }
}

fn bad_request(reason: &str, message: &str) -> RpcError {
    RpcError::with_reason("E_BAD_REQUEST", message, reason)
}

/// Encode a reply envelope at version `v`; an over-budget result becomes `overflow`.
pub fn encode_reply(v: u64, id: &str, reply: Result<&Value, &RpcError>, limit: usize, overflow: &RpcError) -> Vec<u8> {
    #[derive(Serialize)]
    struct Envelope<'a> {
        v: u64,
        id: &'a str,
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        result: Option<&'a Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<&'a RpcError>,
    }
    let frame = |reply: Result<&Value, &RpcError>| {
        encode_frame(&Envelope { v, id, ok: reply.is_ok(), result: reply.ok(), error: reply.err() }, limit)
    };
    frame(reply).or_else(|_| frame(Err(overflow))).expect("small error frames fit every limit")
}

/// What a wire 3 server does with one received line.
#[derive(Debug)]
pub enum Incoming {
    /// A request to dispatch on the selected version.
    Request { id: String, method: String, params: Box<RawValue> },
    /// Write this frame and keep reading (successful negotiation).
    Reply(Vec<u8>),
    /// Write this frame (if any) and close the stream.
    Close(Option<Vec<u8>>),
}

/// Server side of negotiation for a peer that supports exactly the versions in `supported`
/// (private links: `[3]`). Only [`WIRE3`] streams are handled here; a server that also serves
/// legacy wire 2 checks for an ordinary first `v:2` request before calling [`Negotiation::accept`].
#[derive(Debug)]
pub struct Negotiation {
    supported: &'static [u64],
    selected: Option<u64>,
    reply_limit: usize,
}

impl Negotiation {
    pub fn new(supported: &'static [u64], reply_limit: usize) -> Self {
        Negotiation { supported, selected: None, reply_limit }
    }

    pub fn selected(&self) -> Option<u64> {
        self.selected
    }

    fn close(&self, v: u64, id: Option<&str>, error: RpcError) -> Incoming {
        Incoming::Close(id.map(|id| encode_reply(v, id, Err(&error), self.reply_limit, &error)))
    }

    pub fn accept(&mut self, line: &[u8]) -> Incoming {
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
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Offer {
            versions: Vec<u64>,
        }
        if line.len() > REQUEST_LIMIT {
            // No trustworthy correlation ID: close the stream.
            return Incoming::Close(None);
        }
        let Ok(text) = std::str::from_utf8(line) else { return Incoming::Close(None) };
        let reply_v = self.selected.unwrap_or(2);
        let env: Envelope<'_> = match object(text) {
            Ok(env) => env,
            Err(e) => {
                let id = object::<Correlation>(text).ok().map(|c| c.id).filter(|id| valid_id(id));
                return self.close(reply_v, id.as_deref(), bad_request("invalid_request", &e.to_string()));
            }
        };
        match self.selected {
            None if env.v == 2 && env.method == "negotiate" => {
                let offer: Offer = match object(env.params.get()) {
                    Ok(offer) => offer,
                    Err(e) => return self.close(2, Some(&env.id), bad_request("invalid_params", &e.to_string())),
                };
                let mut seen = std::collections::HashSet::new();
                if offer.versions.is_empty()
                    || offer.versions.iter().any(|&v| v == 0 || v > u64::from(u32::MAX) || !seen.insert(v))
                {
                    return self.close(2, Some(&env.id), bad_request("invalid_params", "invalid version offer"));
                }
                match offer.versions.iter().find(|v| self.supported.contains(v)) {
                    Some(&v) => {
                        self.selected = Some(v);
                        let result = json!({"version": v});
                        Incoming::Reply(encode_reply(2, &env.id, Ok(&result), self.reply_limit, &protocol_error(self.supported)))
                    }
                    None => self.close(2, Some(&env.id), protocol_error(self.supported)),
                }
            }
            None => {
                let id = Some(env.id.as_str()).filter(|_| env.v == 2 || valid_id(&env.id));
                self.close(if env.v == WIRE3 { WIRE3 } else { 2 }, id, protocol_error(self.supported))
            }
            Some(v) if env.v != v || env.method == "negotiate" => {
                let id = Some(env.id.as_str()).filter(|id| valid_id(id));
                self.close(v, id, protocol_error(&[v]))
            }
            Some(v) if !valid_id(&env.id) => self.close(v, None, bad_request("invalid_request", "invalid wire 3 ID")),
            Some(_) => Incoming::Request {
                id: env.id,
                method: env.method,
                params: env.params.to_owned(),
            },
        }
    }
}

fn object<'de, T: Deserialize<'de>>(json: &'de str) -> Result<T, serde_json::Error> {
    if !json.trim_start_matches([' ', '\t', '\r', '\n']).starts_with('{') {
        return Err(serde::de::Error::custom("expected a JSON object"));
    }
    serde_json::from_str(json)
}

/// Decode a params object; an error is the wire's `E_BAD_REQUEST` before any side effect.
pub fn params<T: DeserializeOwned>(raw: &RawValue) -> Result<T, RpcError> {
    object(raw.get()).map_err(|e| bad_request("invalid_params", &e.to_string()))
}

// ---------------------------------------------------------------------------------------------
// Client side.

/// One request/reply exchange on a negotiated link. A transport or framing failure is an
/// `io::Error` after which the link is unusable; a peer refusal is the structured `RpcError`.
pub trait Call {
    fn call_value(&mut self, method: &str, params: Value) -> io::Result<Result<Value, RpcError>>;

    fn call<T: DeserializeOwned>(&mut self, method: &str, params: Value) -> io::Result<Result<T, RpcError>> {
        match self.call_value(method, params)? {
            Ok(value) => serde_json::from_value(value).map(Ok).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
            Err(e) => Ok(Err(e)),
        }
    }
}

/// Why a peer cannot be used for wire 3.
#[derive(Debug)]
pub enum NegotiateError {
    Io(io::Error),
    /// The peer refused version 3 (`E_PROTOCOL_VERSION`) or does not know `negotiate`.
    Unsupported(RpcError),
}

impl fmt::Display for NegotiateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "wire 3 negotiation failed: {e}"),
            Self::Unsupported(e) => write!(f, "peer does not support wire 3: {}: {}", e.code, e.message),
        }
    }
}

impl std::error::Error for NegotiateError {}

impl From<NegotiateError> for io::Error {
    fn from(e: NegotiateError) -> io::Error {
        match e {
            NegotiateError::Io(e) => e,
            e @ NegotiateError::Unsupported(_) => io::Error::new(io::ErrorKind::Unsupported, e.to_string()),
        }
    }
}

/// A client on one negotiated wire 3 stream. One outstanding request at a time.
pub struct Client<S: Read + Write> {
    stream: Option<BufReader<S>>,
    next_id: u64,
    reply_limit: usize,
}

fn invalid_data(message: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplyEnvelope<'a> {
    v: u64,
    id: String,
    ok: bool,
    #[serde(borrow, default)]
    result: Option<&'a RawValue>,
    #[serde(borrow, default)]
    error: Option<&'a RawValue>,
}

fn exchange<S: Read + Write, T: DeserializeOwned>(stream: &mut BufReader<S>, v: u64, id: &str, line: &[u8], limit: usize)
    -> io::Result<Result<T, RpcError>>
{
    stream.get_mut().write_all(line)?;
    stream.get_mut().flush()?;
    let bytes = read_line(stream, limit - 1)
        .map_err(|e| match e {
            WireError::Io(e) => e,
            e => invalid_data(e),
        })?
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "peer closed the wire 3 stream"))?;
    if !stream.buffer().is_empty() {
        return Err(invalid_data("unsolicited data on the wire 3 stream"));
    }
    let text = std::str::from_utf8(&bytes).map_err(invalid_data)?;
    let reply: ReplyEnvelope<'_> = object(text).map_err(invalid_data)?;
    if reply.v != v || reply.id != id {
        return Err(invalid_data("wire 3 reply does not match the request"));
    }
    match (reply.ok, reply.result, reply.error) {
        (true, Some(result), None) => object::<T>(result.get()).map(Ok).map_err(invalid_data),
        (false, None, Some(error)) => object::<RpcError>(error.get()).map(Err).map_err(invalid_data),
        _ => Err(invalid_data("invalid wire 3 reply envelope")),
    }
}

impl<S: Read + Write> Client<S> {
    /// Offer `[3]` as the first frame. `reply_limit` counts the LF (host 16 MiB, worker 8 MiB).
    pub fn negotiate(stream: S, reply_limit: usize) -> Result<Self, NegotiateError> {
        let mut stream = BufReader::new(stream);
        let line = encode_frame(&json!({"v": 2, "id": "n", "method": "negotiate", "params": {"versions": [WIRE3]}}),
            REQUEST_LIMIT + 1).map_err(|e| NegotiateError::Io(invalid_data(e)))?;
        match exchange::<_, Value>(&mut stream, 2, "n", &line, reply_limit).map_err(NegotiateError::Io)? {
            Ok(result) if result == json!({"version": WIRE3}) => {
                Ok(Client { stream: Some(stream), next_id: 1, reply_limit })
            }
            Ok(_) => Err(NegotiateError::Io(invalid_data("peer selected another version"))),
            Err(e) if matches!(e.code.as_str(), "E_PROTOCOL_VERSION" | "E_UNKNOWN_METHOD") => {
                Err(NegotiateError::Unsupported(e))
            }
            Err(e) => Err(NegotiateError::Io(invalid_data(format!("negotiation refused: {}: {}", e.code, e.message)))),
        }
    }

    pub fn connected(&self) -> bool {
        self.stream.is_some()
    }

    pub fn get_mut(&mut self) -> Option<&mut S> {
        self.stream.as_mut().map(BufReader::get_mut)
    }

    /// Drop the stream (the peer sees EOF).
    pub fn close(&mut self) {
        self.stream = None;
    }

    /// Decode from the original JSON so typed callers retain field order and reject duplicate keys.
    pub fn call_object<T: DeserializeOwned>(&mut self, method: &str, params: Value) -> io::Result<Result<T, RpcError>> {
        let stream = self.stream.as_mut()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotConnected, "the wire 3 stream was lost"))?;
        let id = format!("r{}", self.next_id);
        let line = match encode_frame(&json!({"v": WIRE3, "id": id, "method": method, "params": params}), REQUEST_LIMIT + 1) {
            Ok(line) => line,
            Err(_) => return Ok(Err(bad_request("invalid_line", "the request exceeds the managed line limit"))),
        };
        self.next_id += 1;
        let result = exchange(stream, WIRE3, &id, &line, self.reply_limit);
        if result.is_err() {
            self.stream = None;
        }
        result
    }
}

impl<S: Read + Write> Call for Client<S> {
    fn call_value(&mut self, method: &str, params: Value) -> io::Result<Result<Value, RpcError>> {
        self.call_object(method, params)
    }

    fn call<T: DeserializeOwned>(&mut self, method: &str, params: Value) -> io::Result<Result<T, RpcError>> {
        self.call_object(method, params)
    }
}

/// Why moving a whole object failed.
#[derive(Debug)]
pub enum MoveError {
    /// Transport failure; the link is gone.
    Io(io::Error),
    /// The peer refused a verb.
    Refused(RpcError),
    /// The local or received bytes do not match the descriptor.
    Invalid(TransferError),
}

impl fmt::Display for MoveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => e.fmt(f),
            Self::Refused(e) => write!(f, "{}: {}", e.code, e.message),
            Self::Invalid(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for MoveError {}

impl From<io::Error> for MoveError {
    fn from(e: io::Error) -> Self {
        MoveError::Io(e)
    }
}

/// Upload the whole of `file` (already validated against `artifact`) to an open upload handle,
/// then seal it. Each chunk is read from the file, never a whole-object buffer.
pub fn send_file(link: &mut impl Call, transfer_id: &TransferId, file: &File, artifact: &Artifact) -> Result<(), MoveError> {
    let mut buf = vec![0u8; CHUNK_MAX as usize];
    let mut offset = 0u64;
    while offset < artifact.length {
        let n = (artifact.length - offset).min(CHUNK_MAX) as usize;
        file.read_exact_at(&mut buf[..n], offset)?;
        let chunk = Chunk::new(offset, &buf[..n]);
        let next: NextOffset = link.call("put_chunk", json!({"transfer_id": transfer_id, "chunk": chunk}))?
            .map_err(MoveError::Refused)?;
        if next.next_offset != offset + n as u64 {
            return Err(MoveError::Io(invalid_data("peer accepted an unexpected prefix")));
        }
        offset = next.next_offset;
    }
    let sealed: Sealed = link.call("put_seal", json!({"transfer_id": transfer_id}))?.map_err(MoveError::Refused)?;
    if sealed.artifact != *artifact {
        return Err(MoveError::Io(invalid_data("peer sealed a different artifact")));
    }
    Ok(())
}

/// Download a pinned object into `dest` (a fresh private file), checking each chunk and then the
/// whole object (length, digest, UTF-8 for text) before returning.
pub fn receive_file(link: &mut impl Call, transfer_id: &TransferId, artifact: &Artifact, kind: Kind, dest: &File)
    -> Result<(), MoveError>
{
    let mut offset = 0u64;
    while offset < artifact.length {
        let n = (artifact.length - offset).min(CHUNK_MAX);
        let chunk: Chunk = link.call("get_chunk", json!({"transfer_id": transfer_id, "offset": offset, "length": n}))?
            .map_err(MoveError::Refused)?;
        if chunk.offset != offset || chunk.length != n {
            return Err(MoveError::Invalid(TransferError::invalid("length")));
        }
        let bytes = chunk.decode().map_err(MoveError::Invalid)?;
        dest.write_all_at(&bytes, offset)?;
        offset += n;
    }
    dest.set_len(artifact.length)?;
    dest.sync_all()?;
    validate_file(dest, artifact, kind).map_err(MoveError::Invalid)
}

/// Snapshot a local regular file and measure its descriptor.
pub fn stage_local(source: &Path, staging: &Path, limit: u64) -> io::Result<(File, Artifact)> {
    let file = snapshot_local(source, staging, limit)?;
    match Artifact::of_file(&file) {
        Ok(artifact) => Ok((file, artifact)),
        Err(e) => {
            let _ = fs::remove_file(staging);
            Err(e)
        }
    }
}

/// Copy a pinned regular file into fresh private staging without following links.
pub fn snapshot_local(source: &Path, staging: &Path, limit: u64) -> io::Result<File> {
    let entry = OpenOptions::new().read(true).custom_flags(libc::O_PATH | libc::O_NOFOLLOW).open(source)?;
    if !entry.metadata()?.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "expected a regular file"));
    }
    let input = File::open(format!("/proc/self/fd/{}", entry.as_raw_fd()))?;
    let mut out = private_file(staging)?;
    let result = (|| {
        let mut bounded = input.take(limit);
        io::copy(&mut bounded, &mut out)?;
        if bounded.limit() == 0 && io::copy(&mut bounded.into_inner().take(1), &mut io::sink())? != 0 {
            return Err(io::Error::new(io::ErrorKind::FileTooLarge, "local file exceeds its budget"));
        }
        out.sync_all()?;
        out.rewind()?;
        Ok(out)
    })();
    if result.is_err() {
        let _ = fs::remove_file(staging);
    }
    result
}

/// Read a line-delimited request on a server stream, bounded before decoding.
pub fn read_request(reader: &mut impl BufRead) -> Result<Option<Vec<u8>>, WireError> {
    read_line(reader, REQUEST_LIMIT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_is_strict_and_canonical() {
        for len in 0..10 {
            let bytes: Vec<u8> = (0..len).map(|i| (i * 37 + 11) as u8).collect();
            assert_eq!(base64_decode(&base64_encode(&bytes)).unwrap(), bytes);
        }
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        for bad in ["Zm8", "Zm9=", "Zm=8", "Zm8=Zm8=", "Zm 8=", "Zm8==", "Zh==", "Zm-_"] {
            assert!(base64_decode(bad).is_none(), "{bad}");
        }
        assert_eq!(CHUNK_TEXT_MAX, base64_encode(&[0; CHUNK_MAX as usize]).len());
    }

    #[test]
    fn utf8_stream_carries_split_scalars() {
        let text = "a€b😀".as_bytes();
        for split in 0..text.len() {
            let mut s = Utf8Stream::default();
            s.feed(&text[..split]);
            s.feed(&text[split..]);
            assert!(s.finish(), "split {split}");
        }
        let mut s = Utf8Stream::default();
        s.feed(&[0xe2, 0x82]);
        assert!(!s.finish());
        s.feed(&[0x41]);
        assert!(!s.finish());
        let mut s = Utf8Stream::default();
        s.feed(&[0xed, 0xa0, 0x80]); // surrogate
        assert!(!s.finish());
    }

    #[test]
    fn negotiation_selects_only_supported_versions() {
        let mut n = Negotiation::new(&[3], 1 << 20);
        let Incoming::Close(Some(reply)) = n.accept(br#"{"v":2,"id":"n","method":"negotiate","params":{"versions":[2]}}"#)
        else { panic!() };
        assert!(String::from_utf8(reply).unwrap().contains(r#""supported":[3]"#));
        let mut n = Negotiation::new(&[3], 1 << 20);
        assert!(matches!(n.accept(br#"{"v":2,"id":"n","method":"negotiate","params":{"versions":[3,3]}}"#), Incoming::Close(Some(_))));
        let mut n = Negotiation::new(&[3], 1 << 20);
        assert!(matches!(n.accept(br#"{"v":3,"id":"a","method":"ping","params":{}}"#), Incoming::Close(Some(_))));
        let mut n = Negotiation::new(&[3], 1 << 20);
        let Incoming::Reply(reply) = n.accept(br#"{"v":2,"id":"n","method":"negotiate","params":{"versions":[4,3]}}"#)
        else { panic!() };
        assert_eq!(reply, b"{\"v\":2,\"id\":\"n\",\"ok\":true,\"result\":{\"version\":3}}\n");
        assert!(matches!(n.accept(br#"{"v":3,"id":"a.b-c_1","method":"ping","params":{}}"#), Incoming::Request { .. }));
        assert!(matches!(n.accept(br#"{"v":3,"id":"a b","method":"ping","params":{}}"#), Incoming::Close(None)));
        let mut n2 = Negotiation::new(&[3], 1 << 20);
        let _ = n2.accept(br#"{"v":2,"id":"n","method":"negotiate","params":{"versions":[3]}}"#);
        assert!(matches!(n2.accept(br#"{"v":2,"id":"x","method":"ping","params":{}}"#), Incoming::Close(Some(_))));
        let mut n3 = Negotiation::new(&[3], 1 << 20);
        let _ = n3.accept(br#"{"v":2,"id":"n","method":"negotiate","params":{"versions":[3]}}"#);
        assert!(matches!(n3.accept(br#"{"v":3,"id":"x","method":"negotiate","params":{"versions":[3]}}"#), Incoming::Close(Some(_))));
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("zorn-transfer-{}-{name}-{}", std::process::id(), new_transfer_id().unwrap()));
        fs::create_dir(&dir).unwrap();
        dir
    }

    #[test]
    fn upload_enforces_prefix_rules_and_validates_at_seal() {
        let dir = scratch("upload");
        let text = "héllo wörld".as_bytes();
        let mut up = Upload::create(&dir.join("u"), Artifact::of(text), Kind::Text).unwrap();
        let reason = |r: Result<u64, TransferError>| r.unwrap_err().reason().unwrap().to_owned();
        assert_eq!(reason(up.put(&Chunk::new(2, &text[2..4]))), "range"); // gap
        assert_eq!(up.put(&Chunk::new(0, &text[..2])).unwrap(), 2); // splits é
        assert_eq!(up.put(&Chunk::new(0, &text[..2])).unwrap(), 2); // duplicate
        assert_eq!(reason(up.put(&Chunk::new(0, b"xx"))), "conflict");
        assert_eq!(reason(up.put(&Chunk::new(1, &text[1..5]))), "range"); // overlapping extension
        assert_eq!(up.seal().unwrap_err().0.reason(), Some("incomplete"));
        let mut bad = Chunk::new(2, &text[2..]);
        bad.sha256 = digest(b"other");
        assert_eq!(reason(up.put(&bad)), "digest");
        bad = Chunk::new(2, &text[2..]);
        bad.data.push_str("====");
        assert_eq!(reason(up.put(&bad)), "encoding");
        assert_eq!(reason(up.put(&Chunk::new(text.len() as u64, b"x"))), "range");
        assert_eq!(up.put(&Chunk::new(2, &text[2..])).unwrap(), text.len() as u64);
        assert_eq!(up.seal().unwrap(), Artifact::of(text));
        assert_eq!(up.seal().unwrap(), Artifact::of(text));
        assert_eq!(reason(up.put(&Chunk::new(0, &text[..1]))), "sealed");
        let path = up.path().to_owned();
        drop(up);
        assert!(!path.exists());

        let invalid = [0xffu8, 0x41];
        let mut up = Upload::create(&dir.join("v"), Artifact::of(&invalid), Kind::Text).unwrap();
        up.put(&Chunk::new(0, &invalid)).unwrap();
        let (e, discarded) = up.seal().unwrap_err();
        assert!(discarded && e.reason() == Some("utf8"));
        let mut lie = Artifact::of(b"abc");
        lie.sha256 = digest(b"abd");
        let mut up = Upload::create(&dir.join("w"), lie, Kind::Binary).unwrap();
        up.put(&Chunk::new(0, b"abc")).unwrap();
        assert_eq!(up.seal().unwrap_err().0.reason(), Some("digest"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn download_serves_exact_ranges() {
        let dir = scratch("download");
        let bytes: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let d = Download::pin_bytes(&dir.join("p"), &bytes).unwrap();
        assert!(!dir.join("p").exists());
        assert_eq!(d.artifact(), &Artifact::of(&bytes));
        assert_eq!(d.get(70_000, 5).unwrap().decode().unwrap(), &bytes[70_000..70_005]);
        assert_eq!(d.get(199_999, 2).unwrap_err().reason(), Some("range"));
        assert_eq!(d.get(0, CHUNK_MAX + 1).unwrap_err().reason(), Some("range"));
        assert_eq!(d.get(0, 0).unwrap_err().reason(), Some("range"));
        fs::remove_dir_all(dir).unwrap();
    }
}
