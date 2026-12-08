//! Patch bundles (DESIGN.md §6, §7.3; ticket tk-c935fa): the merged program of a verified patch,
//! its lineage (`base_ir_hash`, `migrate_from_hash`) and, for a migrating patch, the lowered
//! migration plan, built through the same builder as program bundles.
//!
//! `bundle_hash` is the hash of `generated.c`, which contains the migration code, so two patches
//! that produce the same program through different migrations never share a binary name.

use std::path::Path;

use zorn_check::{CheckedMigrate, MigrationPlan, PatchOutcome, Platform};
use zorn_ir::{Lineage, ProgramIr};
use serde_json::json;

use crate::bundle::{BuildOptions, BundleReport, build_with};
use crate::generate::{GenOptions, Generated, check_canonical, generate_checked_unit, generate_unit};
use crate::migrate::PatchPart;
use crate::CodegenError;

fn internal(message: impl Into<String>) -> CodegenError {
    CodegenError::new("E_INTERNAL", message, json!({}))
}

/// A verified patch, ready to be generated.
pub struct PatchBuild<'a> {
    /// The running program the patch was verified against.
    pub base: &'a ProgramIr,
    /// The merged program.
    pub merged: ProgramIr,
    /// `None` for a code-only patch.
    pub migration: Option<MigrationPlan>,
    /// The checked `migrate` bodies the plan refers to.
    pub bodies: &'a [CheckedMigrate],
    /// The patch text, which the spans of its `migrate` declarations refer to.
    pub patch_source: &'a str,
    /// `ir_hash` of `base`.
    pub base_ir_hash: String,
    // The parsed candidate is canonical only while the public merged IR remains unchanged.
    canonical_merged: ProgramIr,
}

impl<'a> PatchBuild<'a> {
    /// The build of a successful [`zorn_check::verify_patch`] outcome against `base`, from the patch
    /// text that was verified.
    pub fn new(base: &'a ProgramIr, outcome: &'a PatchOutcome, patch_source: &'a str) -> Result<Self, CodegenError> {
        let merged = outcome.merged.as_ref().ok_or_else(|| internal("the patch was not verified"))?;
        let merged_ir = zorn_ir::parse(&merged.ir_json).map_err(|e| internal(format!("cannot decode the merged IR: {e}")))?;
        let base_ir_hash = zorn_ir::finalize(base, None).map_err(|e| internal(format!("cannot finalize the base: {e}")))?.ir_hash;
        if merged.manifest.base_ir_hash.as_deref() != Some(base_ir_hash.as_str()) {
            return Err(internal("the patch was verified against a different base program"));
        }
        Ok(PatchBuild { base, canonical_merged: merged_ir.clone(), merged: merged_ir,
            migration: outcome.plan.clone(), bodies: &outcome.migrations, patch_source, base_ir_hash })
    }

    fn lineage(&self) -> Lineage {
        Lineage { base_ir_hash: self.base_ir_hash.clone(), migration: self.migration.clone() }
    }
}

/// The translation unit of a patch bundle for `triple`.
pub fn generate_patch(patch: &PatchBuild, platform: &Platform, triple: &str) -> Result<Generated, CodegenError> {
    let lineage = patch.lineage();
    let opts = GenOptions { platform, lineage: Some(&lineage), triple };
    let part = patch.migration.as_ref().map(|plan| PatchPart {
        base: patch.base, plan, bodies: patch.bodies, patch_source: patch.patch_source,
    });
    if patch.merged != patch.canonical_merged {
        return generate_unit(&patch.merged, &opts, part.as_ref());
    }
    let canon = check_canonical(patch.merged.clone(), platform)?;
    let fin = zorn_ir::finalize(&canon, Some(&lineage))
        .map_err(|e| internal(format!("cannot finalize the IR: {e}")))?;
    generate_checked_unit(&canon, fin, &opts, part.as_ref())
}

/// Generates, compiles, qualifies and writes a patch bundle into `out_dir`. The lineage comes from
/// the patch, so `opts.lineage` must be `None`.
pub fn build_patch_bundle(patch: &PatchBuild, platform: &Platform, out_dir: &Path, opts: &BuildOptions)
    -> Result<BundleReport, CodegenError>
{
    if opts.lineage.is_some() { return Err(internal("a patch bundle takes its lineage from the patch")); }
    build_with(out_dir, opts, &[], |triple| generate_patch(patch, platform, triple))
}
