//! The read-only resolver behind `agentlang query` (DESIGN.md §8.8.1): one observation of the
//! published base, and the published navigation index of that base's `ir_hash`.
//!
//! A warm query reads the index and its canonical source from the local store and asks the host
//! for nothing but a brief `inspect`. Only a missing, corrupt, mismatched or untrusted entry makes
//! the resolver fetch the running `ir.json`, once, to rebuild and publish the index.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::client::Client;
use crate::navigation_index::{Base, IndexError, IndexStore, Loaded, NavIndex, Outcome, Report, build_unpublished};
use crate::output::Failure;

/// The default store: `$XDG_CACHE_HOME/agentlang/navigation`, else
/// `$HOME/.cache/agentlang/navigation`. Relative or empty variables are ignored, as the XDG base
/// directory specification requires.
pub fn default_store_dir() -> Option<PathBuf> {
    let absolute = |name: &str| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    let cache = absolute("XDG_CACHE_HOME").or_else(|| absolute("HOME").map(|home| home.join(".cache")))?;
    Some(cache.join("agentlang").join("navigation"))
}

/// Whether the store may be read and written: absent (it is created `0700`), or a real directory
/// owned by this user and not writable by group or others. `Err` names why not.
pub fn trusted(dir: &Path) -> Result<(), String> {
    match fs::symlink_metadata(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("untrusted store: {e}")),
        Ok(meta) if !meta.file_type().is_dir() => Err("untrusted store: not a directory".into()),
        // SAFETY: geteuid has no preconditions.
        Ok(meta) if meta.uid() != unsafe { libc::geteuid() } => Err("untrusted store: owned by another user".into()),
        Ok(meta) if meta.mode() & 0o022 != 0 => Err("untrusted store: writable by group or others".into()),
        Ok(_) => Ok(()),
    }
}

/// The opaque host-incarnation ID of the connected peer (§8.8.1): `t` and the first 32 hex digits of
/// the SHA-256 of the boot ID, the peer's pid and its start time in clock ticks since boot. Call it
/// before the observation the ID is attached to: a peer still answering then was alive when its
/// start time was read, so the pid had not been reused.
pub fn target_id(client: &Client) -> Result<String, Failure> {
    let fail = |why: String| Failure::transport(format!("cannot identify the host process: {why}"), json!({}));
    let pid = client.peer_pid().map_err(|e| fail(e.to_string()))?;
    let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").map_err(|e| fail(format!("boot id: {e}")))?;
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).map_err(|e| fail(format!("process {pid}: {e}")))?;
    // Field 22 of proc_pid_stat(5); the command name (field 2) may contain spaces and parentheses.
    let start = stat.rsplit_once(')').and_then(|(_, rest)| rest.split_whitespace().nth(19))
        .ok_or_else(|| fail(format!("process {pid}: no start time")))?;
    let digest = Sha256::digest(format!("agentlang.navigation.target/1\0{}\0{pid}\0{start}", boot.trim()).as_bytes());
    let hex: String = digest.iter().take(16).map(|b| format!("{b:02x}")).collect();
    Ok(format!("t{hex}"))
}

/// One coherent observation of the published base: a brief `inspect`.
pub fn observe(client: &mut Client, target: &str) -> Result<Base, Failure> {
    let inspect = client.call("inspect", json!({"brief": true}))?;
    let generation = inspect["generation"].as_u64();
    let ir_hash = inspect["ir_hash"].as_str().filter(|h| h.len() == 64 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
    match (generation, ir_hash) {
        (Some(generation), Some(ir_hash)) => Ok(Base { target: target.into(), generation, ir_hash: ir_hash.into(), commit_id: None }),
        _ => Err(Failure::transport("the inspect reply has no generation and ir_hash", json!({"method": "inspect"}))),
    }
}

/// A resolved index, how it was obtained, and the bytes read from the store.
pub struct Resolved {
    pub index: NavIndex,
    pub report: Report,
    pub read: Loaded,
}

/// The published index of `base.ir_hash` in `store`, or, when it cannot be served, an index rebuilt
/// from the running `ir.json`. `Ok(None)` means the program changed after `base` was observed: the
/// caller observes again.
pub fn resolve(client: &mut Client, store: &IndexStore, base: &Base) -> Result<Option<Resolved>, Failure> {
    let started = Instant::now();
    let trust = trusted(store.dir());
    let rejected = match &trust {
        Ok(()) => match store.load(&base.ir_hash) {
            Ok((index, read)) => return Ok(Some(Resolved { report: Report::served(&index, started), index, read })),
            Err(reason) => reason,
        },
        Err(reason) => reason.clone(),
    };
    let source = client.call("source", json!({"format": "ir"}))?;
    let ir_json = source["text"].as_str().unwrap_or_default().as_bytes();
    let digest: String = Sha256::digest(ir_json).iter().map(|b| format!("{b:02x}")).collect();
    if digest != base.ir_hash { return Ok(None); }
    let invalid = |e: IndexError| Failure::internal(format!("cannot index the running program {}: {e}", base.ir_hash));
    let (index, mut report) = match trust {
        Ok(()) => {
            let previous = previous_generation(client, store, &base.ir_hash)?;
            store.open(ir_json, previous.as_deref()).map_err(invalid)?
        }
        Err(reason) => build_unpublished(ir_json, &reason).map_err(invalid)?,
    };
    if report.outcome == Outcome::Loaded {
        // `open` accepted a file that `load` refused, for example one without its source beside it.
        report.rejected = Some(rejected);
    }
    Ok(Some(Resolved { index, report, read: Loaded::default() }))
}

/// The newest other generation in the host's history whose index is published, to reuse its
/// unchanged declarations.
fn previous_generation(client: &mut Client, store: &IndexStore, ir_hash: &str) -> Result<Option<String>, Failure> {
    let history = client.call("history", json!({}))?;
    let entries = history["entries"].as_array().cloned().unwrap_or_default();
    Ok(entries.iter().rev().filter_map(|entry| entry["ir_hash"].as_str())
        .find(|hash| *hash != ir_hash && store.path(hash).is_file()).map(String::from))
}

/// The `index` member of a query result.
pub fn report_json(report: &Report) -> Value {
    serde_json::to_value(report).expect("report serializes")
}
