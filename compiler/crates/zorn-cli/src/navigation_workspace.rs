//! Workspace locations for navigation results (DESIGN.md §6 "Optional navigation projections",
//! §8.8.1 "Workspace locations").
//!
//! A local program (`.zorn` or `.zornproj`) is read and checked as `check` would, in a private context.
//! Its locations are trusted only when it is the running program: the same `ir_hash` and the same
//! canonical rendering. A canonical span then maps to the authored range that the formatter's span
//! map records for every node with exactly that output range, provided the file lies under the
//! program's directory. Everything else has no location; the canonical span stands by itself.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Value, json};

use crate::output::Ctx;
use crate::pipeline;

/// The authored range of one canonical range, or `None` when the nodes disagree or lie outside
/// the workspace.
type Mapping = Option<(Arc<str>, usize, usize)>;

pub struct Workspace {
    status: &'static str,
    ir_hash: Option<String>,
    error: Option<(String, String)>,
    /// Workspace-relative path prefix stripped from file labels.
    root: String,
    map: HashMap<(usize, usize), Mapping>,
}

/// `(directory spelling with its trailing slash, final component)`, as project labels are spelled.
fn split(path: &str) -> (&str, &str) {
    match path.rfind('/') {
        Some(i) => (&path[..=i], &path[i + 1..]),
        None => ("", path),
    }
}

impl Workspace {
    /// Checks `program` against the running program `ir_hash`, whose canonical source is `canonical`.
    pub fn open(program: &str, ir_hash: &str, canonical: &str) -> Workspace {
        let (root, _) = split(program);
        let mut workspace = Workspace { status: "invalid", ir_hash: None, error: None, root: root.into(), map: HashMap::new() };
        let mut ctx = Ctx::new(true, None);
        let checked = pipeline::check_file(&mut ctx, program).and_then(|ir| pipeline::finalize(&ir));
        let program = match checked {
            Ok(program) => program,
            Err(failure) => {
                workspace.error = Some((failure.code, failure.message));
                return workspace;
            }
        };
        workspace.ir_hash = Some(program.ir_hash.clone());
        if program.ir_hash != ir_hash {
            workspace.status = "stale";
            return workspace;
        }
        if program.source != canonical {
            workspace.status = "unmapped";
            return workspace;
        }
        workspace.status = "verified";
        for entry in &program.spans.entries {
            let mapping = workspace.relative(&entry.source.file).map(|_| (entry.source.file.clone(), entry.source.start, entry.source.end));
            workspace.map.entry((entry.output.start, entry.output.end))
                .and_modify(|known| if *known != mapping { *known = None })
                .or_insert(mapping);
        }
        workspace
    }

    /// The path of `label` relative to the program's directory, if it lies under it.
    fn relative<'a>(&self, label: &'a str) -> Option<&'a str> {
        let rest = label.strip_prefix(self.root.as_str())?;
        let inside = !rest.is_empty() && !rest.starts_with('/')
            && rest.split('/').all(|part| !part.is_empty() && part != "." && part != "..");
        inside.then_some(rest)
    }

    /// The verified workspace location of the canonical range `span`, or `null`.
    pub fn locate(&self, span: [u64; 2]) -> Value {
        let key = (span[0] as usize, span[1] as usize);
        match self.map.get(&key) {
            Some(Some((file, start, end))) => match self.relative(file) {
                Some(path) => json!({"path": path, "span": [start, end]}),
                None => Value::Null,
            },
            _ => Value::Null,
        }
    }

    /// The `workspace` member of a query result.
    pub fn to_json(&self) -> Value {
        let mut value = json!({"status": self.status, "ir_hash": self.ir_hash});
        if let Some((code, message)) = &self.error {
            value["error"] = json!({"code": code, "message": message});
        }
        value
    }
}
