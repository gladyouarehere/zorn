//! `zorn-codegen-c`: lowers a verified program to deterministic, UB-free C17 with layout proofs,
//! reflection and trap-site tables, and builds it into a Cell Bundle (DESIGN.md §6, §7.1).
//!
//! The entry points are [`generate`] (the translation unit only) and [`build_bundle`] (generate,
//! compile with the system C compiler, qualify the native stack use of the final object, check its
//! symbols, and write the bundle directory). Patch bundles, with their lineage and the lowered
//! migration plan, come from [`generate_patch`] and [`build_patch_bundle`].

mod bundle;
mod generate;
mod lower;
mod migrate;
mod native_adapter;
mod names;
pub mod native_cache;
mod patch_bundle;
mod stack;
mod types;
mod unit;

use zorn_syntax::diag::DiagCodeInfo;
use serde_json::{Value, json};

pub use bundle::{BuildOptions, BundleReport, CompilerProfile, StackPolicy, SymbolReport, Target, build_bundle,
    build_bundle_preserving, check_symbols, copy_atomic, detect_profile, ensure_distinct_output, write_atomic, write_atomic_checked, SYMBOL_ALLOW_LIST};
pub use generate::{GenOptions, Generated, PRAGMA_BLOCK, canonical_program, generate};
pub use native_adapter::native_adapter;
pub use lower::{Callee, FnLower, MigrationLowering, Param, Program, STRIP_ITERS, TrapSite, WHAT_LIMIT};
pub use patch_bundle::{PatchBuild, build_patch_bundle, generate_patch};
pub use stack::{CallGraph, FrameBound, Function, StackReport, qualify_graph, qualify_stack, read_stack_usage};
pub use types::CTypes;
pub use unit::{GeneratedUnit, UnitReport, build_unit, generate_unit};

/// `zorn_rt.h`, embedded so that building a bundle needs no path to the repository.
pub const RT_HEADER: &str = include_str!("../../../../runtime/include/zorn_rt.h");

/// A code-generation or build failure, in the shape of the §8.3 error object.
#[derive(Debug, Clone, PartialEq)]
pub struct CodegenError {
    pub code: &'static str,
    pub message: String,
    pub details: Value,
}

impl CodegenError {
    pub fn new(code: &'static str, message: impl Into<String>, details: Value) -> Self {
        CodegenError { code, message: message.into(), details }
    }

    pub fn to_json(&self) -> Value {
        json!({"code": self.code, "message": self.message, "details": self.details})
    }
}

impl std::fmt::Display for CodegenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for CodegenError {}

pub const DIAG_CODES: &[DiagCodeInfo] = &[DiagCodeInfo {
    code: "E_CC_FAILED",
    title: "C compilation failed",
    explanation: "The system C compiler rejected the generated C, the generated object exports or imports symbols outside the contract, or its native stack use could not be bounded for the build profile. Valid programs always compile, so this is a code-generator bug, never an error in the program.",
    example: "zorn build counter.zorn",
    fix_hint: "Report the bug with details.output; the program itself needs no change.",
}];
