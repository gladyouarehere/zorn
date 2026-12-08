//! Findings caused by known, ticketed compiler bugs.
//!
//! A finding matches an entry by target and exact finding key (the text before ` | ` in its
//! message). Matching findings are reported separately as `known` and do not fail a run unless
//! `--strict` is given. Each entry names a minimized reproducer under `corpus/known/`; the smoke
//! test replays it to prove the bug still reproduces. Remove the entry together with the fix.

use std::path::PathBuf;

use crate::{Finding, TargetKind};

#[derive(Debug)]
pub struct KnownIssue {
    /// Targets that observe the bug; the first one replays the reproducer.
    pub targets: &'static [TargetKind],
    pub key: &'static str,
    /// A file under `corpus/known/`.
    pub reproducer: &'static str,
    pub ticket: &'static str,
}

/// The targets that check diagnostics of `zorn-check`.
const SPAN_TARGETS: &[TargetKind] = &[TargetKind::Check, TargetKind::Ir, TargetKind::Patch];

pub const KNOWN_ISSUES: &[KnownIssue] = &[
    // tk-25ce0f: `zorn-check/src/body.rs` derives sub-spans with `offset`, `head` and `arm_pattern`,
    // which assume that `Name::V` or `module::f` is written on one line without trivia. The parser
    // accepts whitespace, line breaks and comments around `::`; the reported line and column then
    // disagree with the byte offsets, the span can split a UTF-8 character, and with spaces the span
    // covers `:` or comment text instead of the name.
    KnownIssue { targets: SPAN_TARGETS, key: "span-coordinates E_UNKNOWN_VARIANT",
        reproducer: "variant-payload-expr-across-lines.zorn", ticket: "tk-25ce0f" },
    KnownIssue { targets: SPAN_TARGETS, key: "span-coordinates E_UNKNOWN_VARIANT",
        reproducer: "variant-pattern-across-lines.zorn", ticket: "tk-25ce0f" },
    KnownIssue { targets: SPAN_TARGETS, key: "span-not-char-boundary E_UNKNOWN_VARIANT",
        reproducer: "variant-pattern-comment-utf8.zorn", ticket: "tk-25ce0f" },
    KnownIssue { targets: SPAN_TARGETS, key: "span-coordinates E_VARIANT_PAYLOAD",
        reproducer: "variant-pattern-payload-across-lines.zorn", ticket: "tk-25ce0f" },
    KnownIssue { targets: SPAN_TARGETS, key: "span-coordinates E_TYPE_MISMATCH",
        reproducer: "pattern-type-mismatch-across-lines.zorn", ticket: "tk-25ce0f" },
    KnownIssue { targets: SPAN_TARGETS, key: "span-coordinates E_UNKNOWN_NAME",
        reproducer: "qualified-call-across-lines.zorn", ticket: "tk-25ce0f" },
    // tk-7120db: when a doc comment and a line break follow a field projection inside `assert(...)`,
    // the projection's span runs on to the `)` on the next line, and `tail` takes the field name from
    // that end line. A field name longer than the end column saturates the column at 0.
    KnownIssue { targets: SPAN_TARGETS, key: "span-coordinates E_UNKNOWN_FIELD",
        reproducer: "field-doc-comment-across-lines.zorn", ticket: "tk-7120db" },
];

/// The known issue a finding of `target` with `key` belongs to.
pub fn known_issue(target: TargetKind, key: &str) -> Option<&'static KnownIssue> {
    KNOWN_ISSUES.iter().find(|k| k.targets.contains(&target) && k.key == key)
}

impl KnownIssue {
    pub fn reproducer_path(&self) -> PathBuf { crate::corpus::default_corpus().join("known").join(self.reproducer) }
}

impl Finding {
    /// The ticket of the known issue this finding matches.
    pub fn ticket(&self) -> Option<&'static str> { known_issue(self.target, self.key()).map(|k| k.ticket) }
}
