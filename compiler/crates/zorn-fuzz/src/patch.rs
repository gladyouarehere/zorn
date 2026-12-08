//! `patch`: the patch verifier against the live programs of the conformance patch cases.
//!
//! Input encoding: the first line selects the live program (the name of a directory under
//! `tests/conformance/patch/`; any other first line selects one by its FNV-1a hash), and the rest of
//! the input is a `patch.zorn` template. As in the patch conformance tests
//! (`zorn-check/tests/patch_checks.rs`), `{{ir_hash}}` and `{{type_hash:Name}}` are replaced by the
//! live program's hashes; a template naming an unknown type is left as written.

use std::path::Path;

use zorn_check::{Options, Platform, check_program, verify_patch};
use zorn_ir::{FinalIr, ProgramIr};
use zorn_syntax::{FileKind, parse_program};

use crate::mutate::fnv1a;
use crate::props::{Source, check_diagnostics, codes, front_end_registry, has_errors, signature};

/// The label of the patch file in diagnostics.
pub const PATCH_LABEL: &str = "patch.zorn";

/// A verified live program, as the CLI holds it after fetching it from a host.
pub struct LiveBase {
    pub name: String,
    pub ir: ProgramIr,
    pub base: FinalIr,
    pub extra_grants: Vec<String>,
    live_label: String,
}

pub struct PatchTarget {
    pub bases: Vec<LiveBase>,
}

impl PatchTarget {
    /// Loads every `<dir>/*/base.zorn` that verifies as a program, in directory-name order.
    pub fn load(patch_dir: &Path) -> Result<Self, String> {
        let mut dirs: Vec<_> = std::fs::read_dir(patch_dir)
            .map_err(|e| format!("{}: {e}", patch_dir.display()))?
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|path| path.join("base.zorn").is_file())
            .collect();
        dirs.sort();
        let mut bases = Vec::new();
        for dir in dirs {
            let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
            let source = std::fs::read(dir.join("base.zorn")).map_err(|e| format!("{}: {e}", dir.display()))?;
            let Some(base) = LiveBase::new(name, &source, &dir.join("expect.json")) else { continue };
            bases.push(base);
        }
        if bases.is_empty() { return Err(format!("{}: no verifiable patch base programs", patch_dir.display())); }
        Ok(Self { bases })
    }

    /// The live program an input selects and its patch bytes.
    pub fn select<'a>(&self, input: &'a [u8]) -> (&LiveBase, &'a [u8]) {
        let (selector, patch) = match input.iter().position(|&b| b == b'\n') {
            Some(i) => (&input[..i], &input[i + 1..]),
            None => (input, &input[input.len()..]),
        };
        let base = self.bases.iter().find(|b| b.name.as_bytes() == selector)
            .unwrap_or_else(|| &self.bases[(fnv1a(selector) % self.bases.len() as u64) as usize]);
        (base, patch)
    }

    pub fn run(&self, input: &[u8]) -> Result<(), String> { self.run_signature(input).map(drop) }

    pub fn run_signature(&self, input: &[u8]) -> Result<u64, String> {
        let (live, template) = self.select(input);
        let patch_bytes = live.substitute(template);
        let canonical = live.base.source.as_bytes();
        let sources = [
            Source { label: PATCH_LABEL, bytes: &patch_bytes },
            Source { label: &live.live_label, bytes: canonical },
            // zorn_ir::parse labels the decoded live program's spans this way.
            Source { label: "source.zorn", bytes: canonical },
        ];
        let registry = front_end_registry();
        let (ast, diagnostics) = parse_program(&patch_bytes, PATCH_LABEL);
        check_diagnostics(&diagnostics, &sources, &registry)?;
        let Some(ast) = ast.filter(|_| !has_errors(&diagnostics)) else { return Ok(signature(0, &diagnostics)) };
        // The CLI reports E_FILE_KIND for a program given as a patch (pipeline::into_patch).
        let FileKind::Patch(patch) = ast.kind else { return Ok(signature(1, &diagnostics)) };

        let verify = || verify_patch(&live.ir, &live.base.manifest.caps, &live.extra_grants, &patch, Platform::base(), &Options::default());
        let first = verify();
        check_diagnostics(&first.diagnostics, &sources, &registry)?;
        let errors = has_errors(&first.diagnostics);
        // pipeline::checked_patch reports this as E_INTERNAL.
        if !errors && first.merged.is_none() {
            return Err("patch-no-outcome | the verifier returned neither a program nor an error".into());
        }
        let second = verify();
        let facts = |o: &zorn_check::PatchOutcome| (
            serde_json::to_string(&o.diagnostics).unwrap_or_default(),
            o.merged.as_ref().map(|m| (m.ir_hash.clone(), m.ir_json.clone())),
            o.plan.is_some(),
            o.migrations.len(),
        );
        if facts(&first) != facts(&second) {
            return Err(format!("nondeterministic-verify | {:?} then {:?}", codes(&first.diagnostics), codes(&second.diagnostics)));
        }
        // "Nothing mutates the base IR" (zorn-check/src/patch.rs); the conformance tests assert it.
        if zorn_ir::emit(&live.ir).ok().as_deref() != Some(live.base.ir_json.as_slice()) {
            return Err("patch-mutated-base | verification changed the live IR".into());
        }
        if !errors && let Some(merged) = &first.merged {
            // The merged program becomes the next live program; hosts return it as ir.json.
            let parsed = zorn_ir::parse(&merged.ir_json).map_err(|e| format!("patch-merged-ir-parse | {e}"))?;
            let again = zorn_ir::finalize(&parsed, None).map_err(|e| format!("patch-merged-finalize | {e}"))?;
            if again.ir_hash != merged.ir_hash {
                return Err("patch-merged-hash | the decoded merged program has a different ir_hash".into());
            }
        }
        Ok(signature(if errors { 2 } else { 3 }, &first.diagnostics))
    }
}

impl LiveBase {
    fn new(name: String, source: &[u8], expect: &Path) -> Option<Self> {
        let (ast, diagnostics) = parse_program(source, "base.zorn");
        let ast = ast.filter(|_| !has_errors(&diagnostics))?;
        let (mut ir, diagnostics) = zorn_ir::lower(ast);
        if has_errors(&diagnostics) { return None; }
        if has_errors(&check_program(&mut ir, Platform::base(), &Options::default())) { return None; }
        let base = zorn_ir::finalize(&ir, None).ok()?;
        let ir = zorn_ir::parse(&base.ir_json).ok()?;
        let extra_grants = std::fs::read(expect).ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .and_then(|v| v.pointer("/request/grant").cloned())
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        let live_label = format!("<live:{}@{}>", base.manifest.cell_name, &base.ir_hash[..8]);
        Some(Self { name, ir, base, extra_grants, live_label })
    }

    /// Replaces `{{ir_hash}}` and `{{type_hash:Name}}` of known types.
    pub fn substitute(&self, template: &[u8]) -> Vec<u8> {
        const IR: &[u8] = b"{{ir_hash}}";
        const TYPE: &[u8] = b"{{type_hash:";
        let mut out = Vec::with_capacity(template.len());
        let mut i = 0;
        while i < template.len() {
            let rest = &template[i..];
            if rest.starts_with(IR) {
                out.extend_from_slice(self.base.ir_hash.as_bytes());
                i += IR.len();
                continue;
            }
            if rest.starts_with(TYPE)
                && let Some(close) = rest[TYPE.len()..].windows(2).position(|w| w == b"}}")
                && let Ok(name) = std::str::from_utf8(&rest[TYPE.len()..TYPE.len() + close])
                && let Some(layout) = self.ir.types.get(name)
            {
                out.extend_from_slice(layout.type_hash.as_bytes());
                i += TYPE.len() + close + 2;
                continue;
            }
            out.push(template[i]);
            i += 1;
        }
        out
    }
}
