use std::{fs::{File, OpenOptions}, io::{self, BufRead, BufReader, Read}, os::unix::fs::OpenOptionsExt, path::Path};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::output::{Failure, EXIT_REFUSED};

#[derive(Debug, Clone)]
pub(super) struct Anchor {
    pub(super) seq: u64,
    pub(super) commit: u64,
    pub(super) generation: u64,
    pub(super) tick: u64,
    pub(super) bytes: u64,
}

pub(super) struct Journal {
    pub(super) commits: Vec<Value>,
    pub(super) anchors: Vec<Anchor>,
    _lock: File,
}

fn failure(code: &str, message: impl Into<String>) -> Failure {
    Failure::new(EXIT_REFUSED, code, message, json!({}))
}

fn corrupt(message: impl Into<String>) -> Failure { failure("E_STORE_CORRUPT", message) }
fn broken(message: impl Into<String>) -> Failure { failure("E_CHECKPOINT_LINEAGE_BROKEN", message) }

fn number(row: &Value, key: &str) -> Result<u64, String> {
    row.get(key).and_then(Value::as_u64).ok_or_else(|| format!("invalid {key}"))
}
fn optional_number(row: &Value, key: &str) -> Result<Option<u64>, String> {
    match row.get(key) {
        Some(Value::Null) => Ok(None),
        Some(v) => v.as_u64().map(Some).ok_or_else(|| format!("invalid {key}")),
        None => Err(format!("missing {key}")),
    }
}
fn string<'a>(row: &'a Value, key: &str) -> Result<&'a str, String> {
    row.get(key).and_then(Value::as_str).filter(|s| !s.contains('\0')).ok_or_else(|| format!("invalid {key}"))
}
fn hash(row: &Value, key: &str) -> Result<(), String> {
    let s = string(row, key)?;
    if s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) { Ok(()) }
    else { Err(format!("invalid {key}")) }
}
fn flag(row: &Value, key: &str) -> Result<(), String> {
    row.get(key).and_then(Value::as_bool).map(|_| ()).ok_or_else(|| format!("invalid {key}"))
}
fn positive(row: &Value, key: &str) -> Result<u64, String> {
    let n = number(row, key)?;
    if n == 0 { Err(format!("invalid {key}")) } else { Ok(n) }
}
fn strings(row: &Value, key: &str, nonempty: bool, max: usize) -> Result<(), String> {
    let values = row.get(key).and_then(Value::as_array).ok_or_else(|| format!("invalid {key}"))?;
    if values.len() > max || values.iter().any(|v| v.as_str().is_none_or(|s| s.contains('\0') || (nonempty && s.is_empty()))) {
        return Err(format!("invalid {key}"));
    }
    Ok(())
}

fn history(row: &Value, kind: &str) -> Result<Option<u64>, String> {
    let exec = kind == "exec";
    let event_kind = string(row, "kind")?;
    let status = string(row, "status")?;
    if (exec && (event_kind != "exec" || status != "applied"))
        || (!exec && (!matches!(event_kind, "patch" | "rollback") || !matches!(status, "rejected" | "rolled_back"))) {
        return Err("invalid history kind or status".into());
    }
    let rejected = !exec && status == "rejected";
    let generation = optional_number(row, "gen")?;
    if generation == Some(0) || generation.is_some() == rejected { return Err("invalid generation".into()); }
    if rejected { string(row, "ir_hash")?; } else { hash(row, "ir_hash")?; }
    if !(rejected && row.get("state_type_hash") == Some(&Value::Null)) { hash(row, "state_type_hash")?; }
    let parent = optional_number(row, "parent_gen")?;
    if parent == Some(0) || (!exec && parent.is_none()) { return Err("invalid parent_gen".into()); }
    string(row, "note")?;
    number(row, "tick")?;
    if !exec {
        if number(row, "probation_ticks")? > u32::MAX as u64 { return Err("invalid probation_ticks".into()); }
        flag(row, "migrated")?;
        if event_kind == "rollback" {
            let mode = string(row, "mode")?;
            if !matches!(mode, "code" | "snapshot") { return Err("invalid mode".into()); }
            positive(row, "target_gen")?;
            if mode == "snapshot" { number(row, "discarded_ticks")?; }
            else if row.get("discarded_ticks").is_some() { return Err("invalid discarded_ticks".into()); }
        } else if ["mode", "target_gen", "discarded_ticks"].iter().any(|key| row.get(key).is_some()) {
            return Err("invalid patch history".into());
        }
    }
    if exec { string(row, "source")?; } else if row.get("source").is_some() { return Err("invalid source".into()); }
    if row.get("source_truncated").is_some() {
        if !exec { return Err("invalid source_truncated".into()); }
        flag(row, "source_truncated")?;
    }
    if row.get("grant").is_some() { strings(row, "grant", false, usize::MAX)?; }
    if row.get("error").is_some() { string(row, "error")?; }
    if let Some(fault) = row.get("fault") { fault_object(fault)?; }
    Ok(generation)
}
fn fault_object(fault: &Value) -> Result<(), String> {
    if !fault.is_object() { return Err("invalid fault".into()); }
    string(fault, "kind")?;
    Ok(())
}

fn open_regular(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)?;
    if !file.metadata()?.is_file() { return Err(io::Error::new(io::ErrorKind::InvalidData, "not a regular file")); }
    Ok(file)
}

fn bounded_depth(line: &[u8]) -> bool {
    let (mut depth, mut quoted, mut escaped) = (0usize, false, false);
    for &byte in line {
        if quoted {
            if escaped { escaped = false; }
            else if byte == b'\\' { escaped = true; }
            else if byte == b'"' { quoted = false; }
        } else {
            match byte {
                b'"' => quoted = true,
                b'{' | b'[' => {
                    depth += 1;
                    if depth > 32 { return false; }
                }
                b'}' | b']' => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
    }
    true
}

// Parse only complete published records; an unterminated tail was never published.
fn parse_journal(mut input: impl BufRead) -> Result<(Vec<Value>, Vec<Anchor>), Failure> {
    let mut commits: Vec<Value> = Vec::new();
    let mut anchors = Vec::new();
    let (mut last_seq, mut max_gen, mut pending) = (0, 0, false);
    let mut line = Vec::new();
    let mut line_no = 0;
    loop {
        line.clear();
        let mut oversized = false;
        loop {
            let chunk = input.fill_buf().map_err(|e| Failure::io("journal.ndjson", "read", &e))?;
            if chunk.is_empty() { return Ok((commits, anchors)); }
            let end = chunk.iter().position(|&b| b == b'\n');
            let n = end.unwrap_or(chunk.len());
            if !oversized {
                if line.len() + n > 1_048_575 { oversized = true; }
                else { line.extend_from_slice(&chunk[..n]); }
            }
            input.consume(n + usize::from(end.is_some()));
            if end.is_some() { break; }
        }
        line_no += 1;
        let parsed = (|| -> Result<(), String> {
            if oversized || line.is_empty() || !bounded_depth(&line) { return Err("empty, oversized or deeply nested record".into()); }
            let row = zorn_ir::parse_json(&line)?;
            if !row.is_object() { return Err("record is not an object".into()); }
            let seq = positive(&row, "seq")?;
            if seq <= last_seq { return Err("sequence number does not increase".into()); }
            if row.get("time").and_then(Value::as_i64).is_none() { return Err("invalid time".into()); }
            let kind = string(&row, "type")?;
            match kind {
                "reserve" => {
                    let generation = positive(&row, "gen")?;
                    if generation <= max_gen { return Err("generation reservation does not increase".into()); }
                    max_gen = generation;
                    pending = true;
                }
                "commit" => {
                    let generation = positive(&row, "gen")?;
                    if !pending || generation != max_gen { return Err("no matching generation reservation".into()); }
                    let tr = string(&row, "transition")?;
                    if !matches!(tr, "start" | "patch" | "rollback-code" | "rollback-snapshot") { return Err("unknown transition".into()); }
                    let parent = optional_number(&row, "parent")?;
                    let target = optional_number(&row, "target")?;
                    match commits.last() {
                        None if tr != "start" || parent.is_some() => return Err("the first commit must be a start without a parent".into()),
                        Some(head) if tr == "start" || parent != head["seq"].as_u64() || generation <= number(head, "gen")? => return Err("broken parentage or generation".into()),
                        _ => {}
                    }
                    if matches!(tr, "rollback-code" | "rollback-snapshot") != target.is_some()
                        || target.is_some_and(|id| !commits.iter().any(|c| c["seq"].as_u64() == Some(id))) {
                        return Err("invalid rollback target".into());
                    }
                    for key in ["artifact", "ir_hash", "state_type_hash"] { hash(&row, key)?; }
                    match row.get("base_ir_hash") {
                        Some(Value::Null) => {},
                        Some(_) => hash(&row, "base_ir_hash")?,
                        None => return Err("missing base_ir_hash".into()),
                    }
                    if tr == "patch" && commits.last().is_some_and(|head| row["base_ir_hash"] != head["ir_hash"]) {
                        return Err("patch base does not match its parent".into());
                    }
                    if let Some(id) = target {
                        let target_commit = commits.iter().find(|c| c["seq"].as_u64() == Some(id)).unwrap();
                        if ["artifact", "ir_hash", "base_ir_hash", "state_type_hash"].iter().any(|key| row[key] != target_commit[key])
                            || (tr == "rollback-code" && commits.last().is_some_and(|head| row["state_type_hash"] != head["state_type_hash"])) {
                            return Err("rollback does not match its target or parent state".into());
                        }
                    }
                    let tick = number(&row, "tick")?;
                    if number(&row, "probation_ticks")? > u32::MAX as u64 { return Err("invalid probation_ticks".into()); }
                    number(&row, "discarded_ticks")?;
                    flag(&row, "migrated")?;
                    string(&row, "note")?;
                    strings(&row, "grants", true, 1024)?;
                    match row.get("checkpoint") {
                        Some(Value::Null) if !matches!(tr, "start" | "rollback-snapshot") => {},
                        Some(ck) if ck.is_object() => anchors.push(Anchor { seq, commit: seq, generation, tick, bytes: number(ck, "bytes")? }),
                        _ => return Err("invalid or missing result checkpoint".into()),
                    }
                    pending = false;
                    commits.push(row);
                }
                "checkpoint" => {
                    let head = commits.last().ok_or("checkpoint before root commit")?;
                    let commit = number(&row, "commit")?;
                    let generation = number(&row, "gen")?;
                    if Some(commit) != head["seq"].as_u64() || Some(generation) != head["gen"].as_u64() { return Err("checkpoint is not bound to the active commit".into()); }
                    if !matches!(string(&row, "reason")?, "request" | "periodic" | "shutdown" | "restart" | "fault-restore") { return Err("unknown checkpoint reason".into()); }
                    anchors.push(Anchor { seq, commit, generation, tick: number(&row, "tick")?, bytes: number(&row, "bytes")? });
                }
                "attempt" | "exec" | "fault" => {
                    let head = commits.last().ok_or("history event before root commit")?;
                    let generation = if kind == "fault" {
                        let generation = positive(&row, "gen")?;
                        number(&row, "tick")?;
                        fault_object(row.get("fault").ok_or("missing fault")?)?;
                        Some(generation)
                    } else { history(&row, kind)? };
                    if kind == "attempt" && generation.is_some() {
                        if !pending || generation != Some(max_gen) { return Err("no matching generation reservation".into()); }
                        pending = false;
                    }
                    if matches!(kind, "exec" | "fault") && generation != head["gen"].as_u64() { return Err("event does not name active generation".into()); }
                }
                _ => return Err("unknown record type".into()),
            }
            last_seq = seq;
            Ok(())
        })();
        if let Err(why) = parsed { return Err(corrupt(format!("journal record {line_no} is invalid: {why}"))); }
    }
}

impl Journal {
    pub(super) fn open(dir: &Path) -> Result<Self, Failure> {
        let lock_path = dir.join("lock");
        let lock = open_regular(&lock_path).map_err(|e| Failure::io(&lock_path, "open", &e))?;
        match lock.try_lock_shared() {
            Ok(()) => {},
            Err(std::fs::TryLockError::WouldBlock) => return Err(failure("E_STORE_LOCKED", "store is locked by a running host")),
            Err(std::fs::TryLockError::Error(e)) => return Err(Failure::io(&lock_path, "lock", &e)),
        }
        let path = dir.join("journal.ndjson");
        let file = open_regular(&path).map_err(|e| Failure::io(&path, "open", &e))?;
        let (commits, anchors) = parse_journal(BufReader::new(file))?;
        Ok(Self { commits, anchors, _lock: lock })
    }

    pub(super) fn manifest(&self, dir: &Path, anchor: &Anchor) -> Result<zorn_ir::Manifest, Failure> {
        let commit = self.commits.iter().find(|c| c["seq"].as_u64() == Some(anchor.commit))
            .ok_or_else(|| broken("checkpoint names an unknown commit"))?;
        let artifact = commit["artifact"].as_str().expect("validated artifact hash");
        let base = dir.join("artifacts").join(artifact);
        let read = |name: &str| -> Result<Vec<u8>, Failure> {
            let path = base.join(name);
            let file = open_regular(&path).map_err(|e| Failure::io(&path, "open", &e))?;
            if file.metadata().map_err(|e| Failure::io(&path, "stat", &e))?.len() > 64 * 1024 * 1024 {
                return Err(broken(format!("artifact {artifact}/{name} is too large")));
            }
            let mut data = Vec::new();
            file.take(64 * 1024 * 1024 + 1).read_to_end(&mut data).map_err(|e| Failure::io(&path, "read", &e))?;
            if data.len() > 64 * 1024 * 1024 { return Err(broken(format!("artifact {artifact}/{name} is too large"))); }
            Ok(data)
        };
        let binary_path = base.join("cell.so");
        let mut binary = open_regular(&binary_path).map_err(|e| Failure::io(&binary_path, "open", &e))?;
        let mut digest = Sha256::new();
        let mut buf = [0; 65536];
        loop {
            let n = binary.read(&mut buf).map_err(|e| Failure::io(&binary_path, "read", &e))?;
            if n == 0 { break; }
            digest.update(&buf[..n]);
        }
        if format!("{:x}", digest.finalize()) != artifact { return Err(broken(format!("artifact {artifact} digest mismatch"))); }
        let manifest = zorn_ir::parse_manifest(&read("manifest.json")?).map_err(|e| broken(format!("invalid manifest: {e}")))?;
        let ir_bytes = read("ir.json")?;
        if zorn_ir::digest_bytes(&ir_bytes) != manifest.ir_hash || commit["ir_hash"].as_str() != Some(&manifest.ir_hash)
            || commit["state_type_hash"].as_str() != Some(&manifest.state_type_hash)
            || commit.get("base_ir_hash").and_then(Value::as_str) != manifest.base_ir_hash.as_deref() {
            return Err(broken("artifact hashes do not match the journal"));
        }
        if commit["transition"] == "patch" {
            let parent_id = commit["parent"].as_u64().expect("validated parent");
            let parent = self.commits.iter().find(|c| c["seq"].as_u64() == Some(parent_id)).expect("validated parent");
            let old_hash = parent["state_type_hash"].as_str().expect("validated state hash");
            if manifest.migration.as_ref().is_some_and(|m| m.from_state_hash != old_hash)
                || (manifest.state_type_hash != old_hash && manifest.migration.is_none()) {
                return Err(broken("patch migration does not match its parent state"));
            }
        }
        let ir = zorn_ir::parse(&ir_bytes).map_err(|e| broken(format!("invalid artifact IR: {e}")))?;
        let rebuilt = zorn_ir::finalize(&ir, None).map_err(|e| broken(format!("cannot rebuild artifact schema: {e}")))?.manifest;
        let mut types = manifest.types.clone();
        let mut expected = rebuilt.types;
        for ty in types.values_mut().chain(expected.values_mut()) {
            ty.doc = None;
            for field in &mut ty.fields { field.doc = None; }
        }
        if manifest.cell_name != rebuilt.cell_name || manifest.state_type != rebuilt.state_type
            || manifest.state_type_hash != rebuilt.state_type_hash || manifest.state_size != rebuilt.state_size
            || manifest.state_align != rebuilt.state_align || types != expected {
            return Err(broken("manifest schema does not match artifact IR"));
        }
        Ok(manifest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> String {
        let hash = "a".repeat(64);
        format!("{{\"seq\":1,\"time\":0,\"type\":\"reserve\",\"gen\":1}}\n{{\"seq\":2,\"time\":0,\"type\":\"commit\",\"gen\":1,\"parent\":null,\"target\":null,\"transition\":\"start\",\"artifact\":\"{hash}\",\"ir_hash\":\"{hash}\",\"base_ir_hash\":null,\"state_type_hash\":\"{hash}\",\"tick\":0,\"probation_ticks\":0,\"discarded_ticks\":0,\"migrated\":false,\"note\":\"\",\"grants\":[],\"checkpoint\":{{\"bytes\":123}}}}\n")
    }

    #[test]
    fn published_prefix_and_lineage() {
        let data = root();
        let (commits, anchors) = parse_journal(format!("{data}{{broken").as_bytes()).unwrap();
        assert_eq!(commits.len(), 1);
        assert_eq!(anchors[0].seq, 2);
        assert!(parse_journal(format!("{data}{{broken\n").as_bytes()).is_err());
        assert!(parse_journal(data.replace("\"parent\":null", "\"parent\":1").as_bytes()).is_err());
        assert!(parse_journal(data.replace("\"seq\":2", "\"seq\":1").as_bytes()).is_err());
        assert!(parse_journal(data.replace("\"gen\":1,\"parent\"", "\"gen\":2,\"parent\"").as_bytes()).is_err());
        assert!(parse_journal(format!("{data}{{\"seq\":3,\"time\":0,\"type\":\"checkpoint\",\"commit\":1,\"gen\":1,\"tick\":0,\"bytes\":3,\"reason\":\"request\"}}\n").as_bytes()).is_err());
        let tail = "x".repeat(1_048_576);
        assert!(parse_journal(format!("{data}{tail}").as_bytes()).is_ok());
        assert!(parse_journal(format!("{data}{tail}\n").as_bytes()).is_err());
    }

    #[test]
    fn patch_base_and_rollback_identity_are_bound() {
        let data = root();
        let root_commit: Value = serde_json::from_str(data.lines().nth(1).unwrap()).unwrap();
        let mut patch = root_commit.clone();
        patch["seq"] = json!(4);
        patch["gen"] = json!(2);
        patch["parent"] = json!(2);
        patch["transition"] = json!("patch");
        patch["base_ir_hash"] = root_commit["ir_hash"].clone();
        patch["checkpoint"] = Value::Null;
        let reserve = "{\"seq\":3,\"time\":0,\"type\":\"reserve\",\"gen\":2}\n";
        let valid = format!("{data}{reserve}{patch}\n");
        assert!(parse_journal(valid.as_bytes()).is_ok());
        patch["base_ir_hash"] = json!("b".repeat(64));
        assert!(parse_journal(format!("{data}{reserve}{patch}\n").as_bytes()).is_err());

        let mut rollback = root_commit.clone();
        rollback["seq"] = json!(6);
        rollback["gen"] = json!(3);
        rollback["parent"] = json!(4);
        rollback["transition"] = json!("rollback-code");
        rollback["target"] = json!(2);
        rollback["checkpoint"] = Value::Null;
        let reserve = "{\"seq\":5,\"time\":0,\"type\":\"reserve\",\"gen\":3}\n";
        assert!(parse_journal(format!("{valid}{reserve}{rollback}\n").as_bytes()).is_ok());
        rollback["artifact"] = json!("b".repeat(64));
        assert!(parse_journal(format!("{valid}{reserve}{rollback}\n").as_bytes()).is_err());
    }
}
