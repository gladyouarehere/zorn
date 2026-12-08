//! The exact-base check of `zorn prepare` (DESIGN.md §10.4, steps 1–2).
//!
//! The author saved one successful `managed source --json` reply and kept the unedited workspace
//! the edit started from. Before anything is derived, that pristine program must be the saved
//! live program: its canonical IR hash equals the saved hash and its canonical source is the
//! saved text, byte for byte. The saved commit id is carried through exactly; it is never
//! inferred from the hash, because two commits can serve identical source.
//!
//! This is a local consistency check, not authentication: nothing here proves where the reply
//! came from or what happened to the edited copy. No socket, target, compiler subprocess or file
//! write is involved, and the edited program is not read.

use std::fs::{File, Metadata};
use std::path::PathBuf;
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;

use zorn_cli::managed_transfer::{Artifact, TransferError};
use zorn_cli::managed_wire::{Hash, Nonce, SOURCE_LIMIT, SourceResult};
use serde::{Deserialize, Deserializer, Serialize};
use serde::de::IgnoredAny;
use serde_json::json;
use serde_json::value::RawValue;

use super::diff;
use crate::output::{Ctx, EXIT_DIAGNOSTICS, EXIT_REFUSED, EXIT_USAGE, Failure};
use crate::pipeline::{self, Live};

/// Actual bytes of the saved reply file, inclusive, whitespace included (§10.4 step 1).
pub(super) const REPLY_LIMIT: usize = 16 << 20;

/// A pristine program that is the saved live program, and the commit it was served at.
pub(super) struct CheckedBase {
    /// Copied from the reply exactly; never looked up again or derived from the hash.
    pub commit_id: u64,
    /// Decoded from the pristine program's canonical `ir.json`, exactly as `diff` derives from.
    /// Its `ir_hash` is the saved hash.
    pub base: Live,
}

/// Reads the saved reply at `reply`, then checks the program or project at `before` once and
/// compares it with the reply. Fails before `before` is read if the reply is unusable.
pub(super) fn check(ctx: &mut Ctx, reply: &str, before: &str) -> Result<CheckedBase, Failure> {
    let saved = read_reply(reply)?;
    let checked = pipeline::finalize(&pipeline::check_file(ctx, before)?)?;
    compare(reply, before, checked, saved.commit_id, &saved.ir_hash, saved.text.as_bytes())
}

pub(super) const SOURCE_FORMAT: &str = "zorn.managed-source/v3";
pub(super) const PATCH_FORMAT: &str = "zorn.managed-patch/v3";
pub(super) const LOCAL_INPUT_BYTES: usize = 64 << 20;
pub(super) const LOCAL_STORAGE_BYTES: u64 = 256 << 20;
pub(super) type Inputs = Vec<(PathBuf, Metadata)>;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SourceMetadata {
    pub format: String,
    pub commit_id: u64,
    pub ir_hash: Hash,
    pub artifact: Artifact,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PatchMetadata {
    pub format: String,
    pub base_commit: u64,
    pub base_ir_hash: Hash,
    pub patch: Artifact,
    #[serde(default, deserialize_with = "nonce", skip_serializing_if = "Option::is_none")]
    pub nonce: Option<Nonce>,
}

fn nonce<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Nonce>, D::Error> {
    Nonce::deserialize(d).map(Some)
}

pub(super) fn check_streamed(ctx: &mut Ctx, reply: &str, before: &str, source: &str, inputs: &mut Inputs)
    -> Result<CheckedBase, Failure>
{
    let (bytes, metadata) = snapshot(reply, REPLY_LIMIT)?;
    inputs.push((reply.into(), metadata));
    let bytes = checked_reply_bytes(reply, &bytes)?;
    let saved: SourceMetadata = envelope(bytes, "managed", true)
        .and_then(|result| object(result.get()).map_err(|e| e.to_string()))
        .map_err(|e| invalid(reply, "schema", e))?;
    if saved.format != SOURCE_FORMAT {
        return Err(invalid(reply, "schema", "unexpected source metadata format"));
    }
    let bytes = budgeted_snapshot(source, inputs)?;
    let reason = if bytes.len() as u64 != saved.artifact.length { Some("length") }
        else if Artifact::of(&bytes) != saved.artifact { Some("digest") }
        else if std::str::from_utf8(&bytes).is_err() { Some("utf8") }
        else { None };
    if let Some(reason) = reason {
        let e = TransferError::invalid(reason).0;
        return Err(Failure::new(EXIT_USAGE, e.code, e.message, serde_json::Value::Object(e.details)));
    }
    let checked = pipeline::finalize(&check_program(ctx, before, inputs)?)?;
    compare(reply, before, checked, saved.commit_id, &saved.ir_hash, &bytes)
}

pub(super) fn budgeted_snapshot(path: &str, inputs: &mut Inputs) -> Result<Vec<u8>, Failure> {
    let (bytes, metadata) = snapshot(path, LOCAL_INPUT_BYTES)?;
    if bytes.len() > LOCAL_INPUT_BYTES {
        return Err(local_limit("memory", LOCAL_INPUT_BYTES as u64));
    }
    inputs.push((path.into(), metadata));
    Ok(bytes)
}

pub(super) fn local_limit(resource: &str, limit: u64) -> Failure {
    let e = TransferError::limit(resource, limit).0;
    Failure::new(EXIT_REFUSED, e.code, e.message, serde_json::Value::Object(e.details))
}

pub(super) fn check_program(ctx: &mut Ctx, path: &str, inputs: &mut Inputs) -> Result<zorn_ir::ProgramIr, Failure> {
    let ast = if pipeline::is_project(path) {
        let project = crate::project_input::read_project_budgeted(path, |path, metadata| {
            inputs.push((path.into(), metadata));
        }, LOCAL_INPUT_BYTES).map_err(|f| {
            if f.code == "E_USAGE" && f.details["limit"] == "source_bytes" {
                local_limit("memory", LOCAL_INPUT_BYTES as u64)
            } else { f }
        })?;
        pipeline::parse_project(ctx, &project)?
    } else {
        let bytes = budgeted_snapshot(path, inputs)?;
        if !ctx.json {
            ctx.add_source(path, &String::from_utf8_lossy(&bytes));
        }
        pipeline::parse_bytes(ctx, &bytes, path)?
    };
    pipeline::check(ctx, ast)
}

fn compare(reply: &str, before: &str, checked: zorn_ir::FinalIr, commit_id: u64, ir_hash: &Hash, source: &[u8])
    -> Result<CheckedBase, Failure>
{
    if checked.ir_hash != ir_hash.as_str() {
        return Err(Failure::new(EXIT_DIAGNOSTICS, "E_PATCH_STALE_BASE",
            format!("the pristine program {before} is not the saved live program; reconcile it before reapplying the edit"),
            json!({"expected": ir_hash, "actual": checked.ir_hash, "path": before})));
    }
    if checked.source.as_bytes() != source {
        return Err(invalid(reply, "source",
            format!("the saved text is not the canonical source of {before}, although both have IR hash {ir_hash}"))
            .with_detail("before", before.into()));
    }
    Ok(CheckedBase { commit_id, base: diff::checked_base(checked)? })
}

fn invalid(path: &str, reason: &str, message: impl std::fmt::Display) -> Failure {
    Failure::new(EXIT_USAGE, "E_USAGE", format!("invalid source reply {path}: {message}"),
        json!({"path": path, "reason": reason}))
}

fn limit(path: &str, bound: &str, message: impl std::fmt::Display) -> Failure {
    invalid(path, "limit", message).with_detail("limit", bound.into())
}

/// Reads and validates the saved reply file: `E_IO` if it cannot be read as a regular file,
/// `E_USAGE` if it is not exactly one successful `managed source --json` envelope.
fn read_reply(path: &str) -> Result<SourceResult, Failure> {
    let (bytes, _) = snapshot(path, REPLY_LIMIT)?;
    let text = checked_reply_bytes(path, &bytes)?;
    let saved = parse_reply(text).map_err(|e| invalid(path, "schema", e))?;
    if saved.text.len() > SOURCE_LIMIT {
        return Err(limit(path, "source_bytes", format_args!("the saved text exceeds {SOURCE_LIMIT} UTF-8 bytes")));
    }
    Ok(saved)
}

fn checked_reply_bytes<'a>(path: &str, bytes: &'a [u8]) -> Result<&'a str, Failure> {
    if bytes.len() > REPLY_LIMIT {
        return Err(limit(path, "reply_bytes", format_args!("the file exceeds {REPLY_LIMIT} bytes")));
    }
    std::str::from_utf8(bytes).map_err(|e| invalid(path, "schema", e))
}

/// Pin the inode without opening a device or blocking on a FIFO.
pub(super) fn open_regular(path: &str) -> io::Result<(File, Metadata)> {
    let entry = File::options().read(true).custom_flags(libc::O_PATH).open(path)?;
    let metadata = entry.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "expected a regular file"));
    }
    let file = File::open(format!("/proc/self/fd/{}", entry.as_raw_fd()))?;
    Ok((file, metadata))
}

fn snapshot(path: &str, limit: usize) -> Result<(Vec<u8>, Metadata), Failure> {
    let io = |e| Failure::io(path, "read", &e);
    let (file, metadata) = open_regular(path).map_err(io)?;
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes).map_err(io)?;
    Ok((bytes, metadata))
}

/// Decode the successful CLI envelope, with distinct decoded keys and an object result.
pub(super) fn envelope<'a>(text: &'a str, command: &str, empty_diagnostics: bool) -> Result<&'a RawValue, String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Envelope<'a> {
        ok: bool,
        command: String,
        #[serde(borrow)]
        result: &'a RawValue,
        #[serde(borrow)]
        diagnostics: &'a RawValue,
    }
    let env: Envelope<'_> = object(text).map_err(|e| e.to_string())?;
    if !env.ok || env.command != command {
        return Err(format!("expected a successful {command} reply"));
    }
    let diagnostics = env.diagnostics.get().trim_start_matches([' ', '\t', '\n', '\r']);
    if !diagnostics.starts_with('[') {
        return Err("expected a diagnostics array".into());
    }
    if empty_diagnostics && !serde_json::from_str::<Vec<IgnoredAny>>(diagnostics).map_err(|e| e.to_string())?.is_empty() {
        return Err("expected \"diagnostics\": []".into());
    }
    Ok(env.result)
}

fn parse_reply(text: &str) -> Result<SourceResult, String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Saved<'a> {
        text: String,
        ir_hash: Hash,
        #[serde(borrow)]
        commit_id: &'a RawValue,
    }
    let result = envelope(text, "managed", true)?;
    let saved: Saved<'_> = object(result.get()).map_err(|e| format!("result: {e}"))?;
    // Exactly the decimal spelling of a u64: no sign, fraction, exponent, rounding or string.
    let commit = saved.commit_id.get();
    let commit_id = commit.bytes().all(|b| b.is_ascii_digit()).then(|| commit.parse::<u64>().ok()).flatten()
        .ok_or_else(|| format!("result.commit_id: expected an unsigned 64-bit integer, found {commit}"))?;
    Ok(SourceResult { text: saved.text, ir_hash: saved.ir_hash, commit_id })
}

/// A derived struct would also accept a positional array; the envelope and result are objects.
pub(super) fn object<'a, T: Deserialize<'a>>(json: &'a str) -> Result<T, serde_json::Error> {
    if !json.trim_start_matches([' ', '\t', '\n', '\r']).starts_with('{') {
        return Err(serde::de::Error::custom("expected a JSON object"));
    }
    serde_json::from_str(json)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};
    use std::{fs, os::unix::ffi::OsStrExt};

    use super::*;
    use crate::output::EXIT_TARGET;

    /// The packed work-queue example and its frozen canonical IR hash (tests/projects/work_queue).
    const PACKED: &str = include_str!("../../../../../tests/projects/work_queue/expected.zorn");
    const TYPES: &str = include_str!("../../../../../examples/work-queue/types.zorn");
    const OPS: &str = include_str!("../../../../../examples/work-queue/queue/operations.zorn");
    const CELL: &str = include_str!("../../../../../examples/work-queue/cell.zorn");
    const SEED_HASH: &str = "2e5dc5bfcd2a632ecd557808061b7ce5096e2482fc119b790ada565a691ce2c6";
    const PUSH_OLD: &str = "fn queue_push(inout q: QueueState, job: i64) -> bool {\n";
    const PUSH_NEW: &str = "fn queue_push(inout q: QueueState, job: i64) -> bool {\n    if job <= 0 {\n        return false;\n    }\n";

    struct Tmp(PathBuf);

    impl Tmp {
        fn new(tag: &str) -> Tmp {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir()
                .join(format!("alprep-{tag}-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Tmp(dir)
        }

        fn write(&self, name: &str, bytes: impl AsRef<[u8]>) -> String {
            let file = self.0.join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, bytes).unwrap();
            self.path(name)
        }

        fn path(&self, name: &str) -> String { self.0.join(name).to_str().unwrap().to_owned() }

        /// The example as an ordered three-member project.
        fn project(&self, sources: &[&str]) -> String {
            self.write("types.zorn", TYPES);
            self.write("queue/operations.zorn", OPS);
            self.write("cell.zorn", CELL);
            self.write("queue.zornproj", serde_json::to_vec(&json!({"format": "zorn.project/v1", "sources": sources})).unwrap())
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
    }

    /// What `emit` prints for a successful `managed source --json`, from the wire type itself.
    fn reply(text: &str, ir_hash: &str, commit_id: u64) -> String {
        let result = SourceResult { text: text.into(), ir_hash: ir_hash.parse().unwrap(), commit_id };
        let mut line = serde_json::to_string(&json!({"ok": true, "command": "managed", "result": result, "diagnostics": []})).unwrap();
        line.push('\n');
        line
    }

    /// A reply whose fields are spelled by hand.
    fn raw(text: &str, hash: &str, commit: &str) -> String {
        format!(r#"{{"ok":true,"command":"managed","result":{{"text":{},"ir_hash":"{hash}","commit_id":{commit}}},"diagnostics":[]}}"#,
            serde_json::to_string(text).unwrap())
    }

    /// The JSON escape `\uXXXX` of `c`, spelled out so no tool decodes it.
    fn esc(c: char) -> String { format!("{}u{:04x}", '\\', c as u32) }

    fn run(reply: &str, before: &str) -> (Result<CheckedBase, Failure>, Ctx) {
        let mut ctx = Ctx::new(true, None);
        (check(&mut ctx, reply, before), ctx)
    }

    fn failure(result: Result<CheckedBase, Failure>) -> Failure {
        match result { Ok(_) => panic!("expected a failure"), Err(f) => f }
    }

    fn assert_usage(f: &Failure, reason: &str) {
        assert_eq!((f.exit, f.code.as_str(), f.details["reason"].as_str()), (EXIT_USAGE, "E_USAGE", Some(reason)), "{f:?}");
    }

    fn pristine_hash(path: &str) -> String {
        let mut ctx = Ctx::new(true, None);
        pipeline::finalize(&pipeline::check_file(&mut ctx, path).unwrap()).unwrap().ir_hash
    }

    #[test]
    fn prepare_base_accepts_the_saved_program_and_copies_the_exact_commit() {
        let tmp = Tmp::new("ok");
        let single = tmp.write("before.zorn", PACKED);
        let project = tmp.project(&["types.zorn", "queue/operations.zorn", "cell.zorn"]);
        assert_eq!(pristine_hash(&single), SEED_HASH, "frozen fixture");
        // Identical source at different commits is legitimate offline; the id is never rounded.
        for (i, commit) in [0, 1, 7, 1 << 53, (1 << 53) + 1, u64::MAX - 1, u64::MAX].into_iter().enumerate() {
            let saved = tmp.write(&format!("reply-{i}.json"), reply(PACKED, SEED_HASH, commit));
            for before in [&single, &project] {
                let (result, ctx) = run(&saved, before);
                let checked = result.unwrap_or_else(|f| panic!("{before}: {f:?}"));
                assert_eq!((checked.commit_id, checked.base.ir_hash.as_str()), (commit, SEED_HASH));
                assert!(checked.base.granted.is_empty() && !checked.base.cell_name.is_empty());
                assert!(ctx.diagnostics.is_empty(), "{:?}", ctx.diagnostics);
            }
        }
        let spelled = tmp.write("max.json", raw(PACKED, SEED_HASH, "18446744073709551615"));
        assert_eq!(run(&spelled, &single).0.unwrap().commit_id, u64::MAX);
        // Key order and insignificant JSON whitespace are not part of the contract.
        let reordered = format!("\r\n\t {{ \"diagnostics\" : [ ] , \"result\" : {{\"commit_id\" : 3, \"ir_hash\":\"{SEED_HASH}\", \"text\":{}}}, \"command\":\"managed\", \"ok\":true }} \n\n",
            serde_json::to_string(PACKED).unwrap());
        assert_eq!(run(&tmp.write("ws.json", reordered), &single).0.unwrap().commit_id, 3);
        // An escaped key is the same key once decoded.
        let escaped = raw(PACKED, SEED_HASH, "4").replace(r#""command""#, &format!(r#""{}ommand""#, esc('c')))
            .replace(r#""commit_id""#, &format!(r#""commit{}id""#, esc('_')));
        assert!(esc('c').len() == 6 && escaped.contains(&esc('c')) && !escaped.contains(r#""command""#));
        assert_eq!(run(&tmp.write("esc.json", escaped), &single).0.unwrap().commit_id, 4);
        // The base is the same one `diff` derives from.
        let mut ctx = Ctx::new(true, None);
        let via_diff = diff::checked_base(pipeline::finalize(&pipeline::check_file(&mut ctx, &single).unwrap()).unwrap()).unwrap();
        let checked = run(&tmp.path("reply-0.json"), &project).0.unwrap();
        assert_eq!(zorn_ir::emit(&checked.base.ir).unwrap(), zorn_ir::emit(&via_diff.ir).unwrap());
    }

    #[test]
    fn prepare_base_bounds_actual_reply_bytes_including_whitespace() {
        let tmp = Tmp::new("bytes");
        let before = tmp.write("before.zorn", PACKED);
        let line = reply(PACKED, SEED_HASH, 9);
        let pad = |n: usize| { let mut s = line.clone(); s.push_str(&" ".repeat(n - line.len())); s };
        let exact = tmp.write("exact.json", pad(REPLY_LIMIT));
        assert_eq!(fs::metadata(&exact).unwrap().len(), REPLY_LIMIT as u64);
        assert_eq!(run(&exact, &before).0.unwrap().commit_id, 9);
        let over = tmp.write("over.json", pad(REPLY_LIMIT + 1));
        let f = failure(run(&over, &before).0);
        assert_usage(&f, "limit");
        assert_eq!(f.details["limit"], "reply_bytes");
    }

    #[test]
    fn prepare_base_bounds_saved_text_in_utf8_bytes() {
        // 'é' is two bytes: count bytes, not characters.
        let at = "é".repeat(SOURCE_LIMIT / 2);
        assert_eq!(parse_reply(&raw(&at, SEED_HASH, "1")).unwrap().text.len(), SOURCE_LIMIT);
        let tmp = Tmp::new("text");
        let before = tmp.write("before.zorn", PACKED);
        // At the bound the reply is well formed and fails only the comparison with the program.
        assert_usage(&failure(run(&tmp.write("at.json", raw(&at, SEED_HASH, "1")), &before).0), "source");
        let over = tmp.write("over.json", raw(&format!("{at}x"), SEED_HASH, "1"));
        let f = failure(run(&over, &before).0);
        assert_usage(&f, "limit");
        assert_eq!(f.details["limit"], "source_bytes");
    }

    #[test]
    fn prepare_base_rejects_any_other_envelope_as_usage() {
        let good = raw("x", SEED_HASH, "1");
        assert!(parse_reply(&good).is_ok());
        let hash = format!(r#""ir_hash":"{SEED_HASH}""#);
        let cases: Vec<(&str, String)> = vec![
            ("empty", String::new()),
            ("whitespace", " \n".into()),
            ("array", "[true,\"managed\",{},[]]".into()),
            ("null", "null".into()),
            ("missing ok", good.replace(r#""ok":true,"#, "")),
            ("missing command", good.replace(r#""command":"managed","#, "")),
            ("missing result", r#"{"ok":true,"command":"managed","diagnostics":[]}"#.into()),
            ("missing diagnostics", good.replace(r#","diagnostics":[]"#, "")),
            ("missing text", good.replace(r#""text":"x","#, "")),
            ("missing hash", good.replace(&format!("{hash},"), "")),
            ("missing commit", good.replace(r#","commit_id":1"#, "")),
            ("extra error", good.replace(r#""ok":true"#, r#""ok":true,"error":null"#)),
            ("extra v", good.replace(r#""ok":true"#, r#""v":2,"ok":true"#)),
            ("extra result key", good.replace(r#""commit_id":1"#, r#""commit_id":1,"granted":[]"#)),
            ("duplicate ok", good.replace(r#""ok":true"#, r#""ok":true,"ok":true"#)),
            ("duplicate result", good.replace(r#","diagnostics""#, r#","result":{},"diagnostics""#)),
            ("duplicate text", good.replace(r#""text":"x""#, r#""text":"x","text":"x""#)),
            ("duplicate commit", good.replace(r#""commit_id":1"#, r#""commit_id":1,"commit_id":1"#)),
            ("escaped duplicate", good.replace(r#""ok":true"#, &format!(r#""ok":true,"{}k":true"#, esc('o')))),
            ("escaped duplicate hash", good.replace(&hash, &format!(r#"{hash},"ir{}hash":"{SEED_HASH}""#, esc('_')))),
            ("unknown escaped key", good.replace(r#""ok":true"#, &format!(r#""o{}":true,"o{}ay":1"#, esc('k'), esc('k')))),
            ("case of key", good.replace(r#""ok""#, r#""OK""#)),
            ("ok false", good.replace(r#""ok":true"#, r#""ok":false"#)),
            ("ok string", good.replace(r#""ok":true"#, r#""ok":"true""#)),
            ("command source", good.replace(r#""managed""#, r#""source""#)),
            ("command spacing", good.replace(r#""managed""#, r#""managed ""#)),
            ("diagnostics warning", good.replace(r#""diagnostics":[]"#, r#""diagnostics":[{"code":"W"}]"#)),
            ("diagnostics object", good.replace(r#""diagnostics":[]"#, r#""diagnostics":{}"#)),
            ("diagnostics null", good.replace(r#""diagnostics":[]"#, r#""diagnostics":null"#)),
            ("result array", format!(r#"{{"ok":true,"command":"managed","result":["x","{SEED_HASH}",1],"diagnostics":[]}}"#)),
            ("result null", r#"{"ok":true,"command":"managed","result":null,"diagnostics":[]}"#.into()),
            ("text number", good.replace(r#""text":"x""#, r#""text":1"#)),
            ("lone surrogate", good.replace(r#""text":"x""#, r#""text":"\ud800""#)),
            ("bad escape", good.replace(r#""text":"x""#, r#""text":"\q""#)),
            ("raw control", good.replace(r#""text":"x""#, "\"text\":\"a\nb\"")),
            ("uppercase hash", good.replace(SEED_HASH, &SEED_HASH.to_uppercase())),
            ("prefixed hash", good.replace(SEED_HASH, &format!("#{SEED_HASH}"))),
            ("short hash", good.replace(SEED_HASH, &SEED_HASH[..63])),
            ("long hash", good.replace(SEED_HASH, &format!("{SEED_HASH}0"))),
            ("hash prefix", good.replace(SEED_HASH, &SEED_HASH[..8])),
            ("commit negative", good.replace(r#""commit_id":1"#, r#""commit_id":-1"#)),
            ("commit negative zero", good.replace(r#""commit_id":1"#, r#""commit_id":-0"#)),
            ("commit fraction", good.replace(r#""commit_id":1"#, r#""commit_id":1.0"#)),
            ("commit exponent", good.replace(r#""commit_id":1"#, r#""commit_id":1e3"#)),
            ("commit leading zero", good.replace(r#""commit_id":1"#, r#""commit_id":01"#)),
            ("commit string", good.replace(r#""commit_id":1"#, r#""commit_id":"1""#)),
            ("commit null", good.replace(r#""commit_id":1"#, r#""commit_id":null"#)),
            ("commit overflow", good.replace(r#""commit_id":1"#, r#""commit_id":18446744073709551616"#)),
            ("commit huge", good.replace(r#""commit_id":1"#, &format!(r#""commit_id":{}"#, "9".repeat(400)))),
            ("trailing object", format!("{good}{{}}")),
            ("trailing second reply", format!("{good}\n{good}\n")),
            ("trailing text", format!("{good} x")),
            ("trailing comma", format!("{good},")),
            ("byte order mark", format!("\u{feff}{good}")),
            ("unicode space", format!("\u{a0}{good}")),
            ("nested depth", format!("{}{}", "[".repeat(200), "]".repeat(200))),
        ];
        for (name, text) in &cases {
            assert!(parse_reply(text).is_err(), "{name} accepted: {text}");
        }
        // The same failures through the file reader, plus encodings `&str` cannot hold. The
        // pristine program is missing, so any outcome other than E_USAGE would mean it was read.
        let tmp = Tmp::new("schema");
        let missing = tmp.path("missing.zorn");
        let mut files: Vec<(String, Vec<u8>)> = cases.into_iter().map(|(n, t)| (n.to_owned(), t.into_bytes())).collect();
        let mut invalid = good.clone().into_bytes();
        let x = invalid.iter().rposition(|&b| b == b'x').unwrap();
        invalid[x] = 0xff; // inside the text string
        files.push(("invalid utf-8".into(), invalid));
        files.push(("overlong".into(), [&good.as_bytes()[..good.len() - 1], &[0xc0, 0xaf, b'}']].concat()));
        files.push(("utf-16".into(), good.encode_utf16().flat_map(u16::to_le_bytes).collect()));
        files.push(("nul".into(), [good.as_bytes(), b"\0"].concat()));
        for (i, (name, bytes)) in files.iter().enumerate() {
            let path = tmp.write(&format!("bad-{i}.json"), bytes);
            let f = failure(run(&path, &missing).0);
            assert_usage(&f, "schema");
            assert_eq!(f.details["path"].as_str(), Some(path.as_str()), "{name}");
        }
    }

    #[test]
    fn prepare_base_reads_only_a_regular_file_without_blocking() {
        let tmp = Tmp::new("io");
        let before = tmp.write("before.zorn", PACKED);
        let fifo = tmp.path("reply.fifo");
        let name = std::ffi::CString::new(Path::new(&fifo).as_os_str().as_bytes()).unwrap();
        // SAFETY: a valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        fs::create_dir(tmp.0.join("dir.json")).unwrap();
        let started = Instant::now();
        for path in [fifo, tmp.path("dir.json"), tmp.path("missing.json"), "/dev/null".into(), "/dev/zero".into(), String::new()] {
            let f = failure(run(&path, &before).0);
            assert_eq!((f.exit, f.code.as_str()), (EXIT_TARGET, "E_IO"), "{path}: {f:?}");
            assert_eq!(f.details["path"].as_str(), Some(path.as_str()));
        }
        assert!(started.elapsed() < Duration::from_secs(5), "a special file blocked");
        // A symlink names a regular file explicitly; only the opened inode's kind matters.
        let saved = tmp.write("reply.json", reply(PACKED, SEED_HASH, 5));
        std::os::unix::fs::symlink(&saved, tmp.0.join("link.json")).unwrap();
        assert_eq!(run(&tmp.path("link.json"), &before).0.unwrap().commit_id, 5);
    }

    #[test]
    fn prepare_base_refuses_a_stale_pristine_workspace_with_both_hashes() {
        let tmp = Tmp::new("stale");
        let saved = tmp.write("reply.json", reply(PACKED, SEED_HASH, 11));
        assert_eq!(PACKED.matches(PUSH_OLD).count(), 1);
        let stale = tmp.write("stale.zorn", PACKED.replace(PUSH_OLD, PUSH_NEW));
        let actual = pristine_hash(&stale);
        assert_ne!(actual, SEED_HASH);
        let f = failure(run(&saved, &stale).0);
        assert_eq!((f.exit, f.code.as_str()), (EXIT_DIAGNOSTICS, "E_PATCH_STALE_BASE"), "{f:?}");
        assert_eq!((f.details["expected"].as_str(), f.details["actual"].as_str()), (Some(SEED_HASH), Some(actual.as_str())));
        // Saved text of the edited program does not help: the saved hash is still the old one.
        let mixed = tmp.write("mixed.json", reply(&fs::read_to_string(&stale).unwrap(), SEED_HASH, 11));
        assert_eq!(failure(run(&mixed, &stale).0).code, "E_PATCH_STALE_BASE");
        // A stale project member is refused the same way.
        tmp.project(&["types.zorn", "queue/operations.zorn", "cell.zorn"]);
        tmp.write("queue/operations.zorn", OPS.replace(PUSH_OLD, PUSH_NEW));
        let f = failure(run(&saved, &tmp.path("queue.zornproj")).0);
        assert_eq!((f.code.as_str(), f.details["actual"].as_str()), ("E_PATCH_STALE_BASE", Some(actual.as_str())));
    }

    #[test]
    fn prepare_base_requires_the_exact_canonical_text_at_a_matching_hash() {
        let tmp = Tmp::new("text");
        let before = tmp.write("before.zorn", PACKED);
        // The pristine file need not be canonical itself; its canonical source is compared.
        let padded = tmp.write("padded.zorn", format!("{PACKED}\n\n  \n"));
        let saved = tmp.write("reply.json", reply(PACKED, SEED_HASH, 2));
        assert_eq!(run(&saved, &padded).0.unwrap().commit_id, 2);
        // The saved text must be the canonical source byte for byte, even where the IR hash
        // cannot tell: trailing whitespace, a line ending, a changed or moved comment.
        let comment = "// the capacity; the cell in cell.zorn states both as invariants.";
        assert!(PACKED.contains(comment));
        let altered = [
            format!("{PACKED}\n"),
            format!("{PACKED} "),
            PACKED.trim_end().to_owned(),
            PACKED.replace('\n', "\r\n"),
            PACKED.replacen(comment, "// the capacity; cell.zorn states both as invariants.", 1),
        ];
        for (i, text) in altered.iter().enumerate() {
            let path = tmp.write(&format!("altered-{i}.json"), reply(text, SEED_HASH, 2));
            let f = failure(run(&path, &before).0);
            assert_usage(&f, "source");
            assert_eq!(f.details["before"].as_str(), Some(before.as_str()));
        }
    }

    #[test]
    fn prepare_base_compares_ordered_project_declarations() {
        let tmp = Tmp::new("order");
        let saved = tmp.write("reply.json", reply(PACKED, SEED_HASH, 3));
        // Repartitioning members while keeping the declaration order is the same program.
        let ops_cell = format!("{OPS}{CELL}");
        tmp.write("all/ops_cell.zorn", &ops_cell);
        tmp.write("all/types.zorn", TYPES);
        let merged = tmp.write("merged.zornproj", r#"{"format":"zorn.project/v1","sources":["all/types.zorn","all/ops_cell.zorn"]}"#);
        assert_eq!(run(&saved, &merged).0.unwrap().commit_id, 3);
        // Reordering declarations is a different pristine program: it is refused, never
        // accepted, whether or not its IR hash happens to change.
        let reordered = tmp.project(&["cell.zorn", "types.zorn", "queue/operations.zorn"]);
        let f = failure(run(&saved, &reordered).0);
        assert!(matches!(f.code.as_str(), "E_PATCH_STALE_BASE" | "E_USAGE"), "{f:?}");
        if f.code == "E_PATCH_STALE_BASE" { assert_eq!(f.details["actual"].as_str(), Some(pristine_hash(&reordered).as_str())); }
        else { assert_usage(&f, "source"); }
    }

    #[test]
    fn prepare_base_keeps_source_diagnostics_and_checks_the_reply_first() {
        let tmp = Tmp::new("diag");
        let saved = tmp.write("reply.json", reply(PACKED, SEED_HASH, 1));
        let broken = tmp.write("broken.zorn", PACKED.replace(PUSH_OLD, "fn queue_push(inout q: QueueState, job: i64) -> bool {\n    let x: i64 = true;\n"));
        let (result, ctx) = run(&saved, &broken);
        let f = failure(result);
        assert_eq!((f.exit, f.code.as_str()), (EXIT_DIAGNOSTICS, "E_TYPE_MISMATCH"), "{f:?}");
        assert!(ctx.diagnostics.iter().any(|d| d.code == "E_TYPE_MISMATCH" && *d.span.file == *broken));
        // A patch is not a pristine program.
        let patch = tmp.write("patch.zorn", format!("patch cell work_queue base #{SEED_HASH} {{\n}}\n"));
        assert_eq!(failure(run(&saved, &patch).0).exit, EXIT_DIAGNOSTICS);
        // Project input rules are the ordinary ones.
        let bad_project = tmp.write("bad.zornproj", r#"{"format":"zorn.project/v1","sources":["../x.zorn"]}"#);
        assert_usage(&failure(run(&saved, &bad_project).0), "path");
        let f = failure(run(&saved, &tmp.path("absent.zorn")).0);
        assert_eq!((f.exit, f.code.as_str()), (EXIT_TARGET, "E_IO"));
        // A bad reply is reported before the pristine program is read or checked.
        let bad = tmp.write("bad.json", "{}");
        let (result, ctx) = run(&bad, &broken);
        assert_usage(&failure(result), "schema");
        assert!(ctx.diagnostics.is_empty() && ctx.sources.is_empty());
    }
}
