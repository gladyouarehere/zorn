//! Read the same project graph as the CLI, overlay editor buffers, then run its compiler passes.
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use serde_json::{Value, json};
use zorn_syntax::{Diagnostic, diag::Severity};
use super::text;

#[derive(Clone)]
pub struct Document {
    pub uri: String,
    pub text: String,
    pub bytes: Vec<u8>,
    pub version: Option<i64>,
}

pub struct Buffer {
    pub text: String,
    pub version: i64,
}

#[derive(Default)]
pub struct Snapshot {
    pub documents: BTreeMap<String, Document>,
    pub labels: BTreeMap<String, String>,
    pub ir: Option<zorn_ir::ProgramIr>,
}

impl Snapshot {
    pub fn document(&self, uri: &str) -> Option<&Document> {
        let canonical = text::uri(&text::uri_path(uri)?);
        self.documents.get(&canonical)
    }

    pub fn by_label(&self, label: &str) -> Option<&Document> {
        self.documents.get(self.labels.get(label)?)
    }
}

pub struct Workspace {
    project: PathBuf,
    pub buffers: BTreeMap<String, Buffer>,
    pub snapshot: Snapshot,
    published: BTreeSet<String>,
}

impl Workspace {
    pub fn new(project: PathBuf) -> Self {
        Self { project: text::path(&project), buffers: BTreeMap::new(), snapshot: Snapshot::default(), published: BTreeSet::new() }
    }

    pub fn set_buffer(&mut self, uri: &str, text_value: String, version: i64, open: bool) -> bool {
        let Some(path) = text::uri_path(uri) else { return false };
        let uri = text::uri(&path);
        if !open && !self.buffers.contains_key(&uri) { return false; }
        if self.buffers.get(&uri).is_some_and(|buffer| version <= buffer.version) { return false; }
        self.buffers.insert(uri, Buffer { text: text_value, version });
        true
    }

    pub fn close_buffer(&mut self, uri: &str) {
        if let Some(path) = text::uri_path(uri) { self.buffers.remove(&text::uri(&path)); }
    }

    /// One notification per source, including empty diagnostics to clear earlier errors.
    pub fn refresh(&mut self) -> Vec<Value> {
        let mut snapshot = Snapshot::default();
        let mut diagnostics: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        let manifest_uri = text::uri(&self.project);
        let project_path = self.project.to_string_lossy();
        match zorn_cli::project_input::read_project_recorded(&project_path, |_, _| {}) {
            Err(failure) => {
                diagnostics.entry(manifest_uri).or_default().push(json!({
                    "range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},
                    "severity":1,"source":"zorn","code":failure.code,"message":failure.message,
                    "data":{"details":failure.details}
                }));
            }
            Ok(mut project) => {
                for unit in &mut project.units {
                    for (label, bytes) in &mut unit.members {
                        let uri = text::uri(&text::path(&PathBuf::from(&*label)));
                        let version = self.buffers.get(&uri).map(|buffer| {
                            *bytes = buffer.text.as_bytes().to_vec();
                            buffer.version
                        });
                        let doc = Document { uri: uri.clone(), text: String::from_utf8_lossy(bytes).into_owned(), bytes: bytes.clone(), version };
                        snapshot.labels.insert(label.clone(), uri.clone());
                        snapshot.documents.insert(uri.clone(), doc);
                        diagnostics.entry(uri).or_default();
                    }
                }
                let (program, mut all) = zorn_syntax::parse_modules(&project.units, 0);
                if let Some(program) = program {
                    let (mut ir, mut lowered) = zorn_ir::lower(program);
                    if !lowered.iter().any(|d| d.severity == Severity::Error) {
                        lowered.extend(zorn_check::check_program(&mut ir, zorn_check::Platform::base(), &zorn_check::Options::default()));
                    }
                    all.extend(lowered);
                    snapshot.ir = Some(ir);
                }
                for diag in all {
                    if let Some(doc) = snapshot.by_label(&diag.span.file) {
                        diagnostics.entry(doc.uri.clone()).or_default().push(lsp_diagnostic(doc, &diag));
                    } else {
                        // A compiler-generated site with no project member is reported on the manifest.
                        diagnostics.entry(manifest_uri.clone()).or_default().push(json!({
                            "range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},
                            "severity":if diag.severity == Severity::Error {1} else {2},
                            "source":"zorn","code":diag.code,"message":diag.message,"data":diag
                        }));
                    }
                }
            }
        }
        let current = diagnostics.keys().cloned().collect();
        for old in &self.published { diagnostics.entry(old.clone()).or_default(); }
        self.published = current;
        let notifications = diagnostics.into_iter().map(|(uri, diagnostics)| {
            let mut params = json!({"uri":uri,"diagnostics":diagnostics});
            if let Some(version) = snapshot.documents.get(&uri).and_then(|d| d.version) {
                params["version"] = json!(version);
            }
            json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":params})
        }).collect();
        self.snapshot = snapshot;
        notifications
    }
}

fn lsp_diagnostic(doc: &Document, diagnostic: &Diagnostic) -> Value {
    json!({
        "range":text::byte_range(&doc.bytes, diagnostic.span.start, diagnostic.span.end),
        "severity":if diagnostic.severity == Severity::Error {1} else {2},
        "code":diagnostic.code,"source":"zorn","message":diagnostic.message,
        "data":{"details":diagnostic.details,"fixes":diagnostic.fixes}
    })
}
