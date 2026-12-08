//! Properties every diagnostic must satisfy (DESIGN.md §8.4).

use zorn_syntax::{Diagnostic, Span, diag::DiagCodeInfo};

/// The tables that register the codes the front end can emit. `zorn-check`'s own test
/// (`every_emitted_code_is_registered`) uses the same three tables.
pub fn front_end_registry() -> [&'static [DiagCodeInfo]; 3] {
    [zorn_syntax::DIAG_CODES, zorn_ir::DIAG_CODES, zorn_check::DIAG_CODES]
}

/// A source a diagnostic span may address, by its label.
pub struct Source<'a> {
    pub label: &'a str,
    pub bytes: &'a [u8],
}

/// Checks every diagnostic: a registered code, a non-empty one-line message and spans (the
/// diagnostic's and its fixes') that address a known source with consistent coordinates.
pub fn check_diagnostics(diagnostics: &[Diagnostic], sources: &[Source], registry: &[&[DiagCodeInfo]]) -> Result<(), String> {
    for d in diagnostics {
        if !registry.iter().any(|table| table.iter().any(|info| info.code == d.code)) {
            return Err(format!("unregistered-code {} | message {:?}", d.code, d.message));
        }
        if d.message.trim().is_empty() {
            return Err(format!("empty-message {} | span {}..{}", d.code, d.span.start, d.span.end));
        }
        check_span(d.code, "span", &d.span, sources)?;
        for fix in &d.fixes {
            check_span(d.code, "fix span", &fix.span, sources)?;
        }
    }
    Ok(())
}

/// A half-open byte range inside its file, on character boundaries, whose 1-based line and
/// Unicode-scalar column coordinates (§8.4) describe the same positions as its byte offsets.
pub fn check_span(code: &str, what: &str, span: &Span, sources: &[Source]) -> Result<(), String> {
    let Some(source) = sources.iter().find(|s| s.label == span.file.as_ref()) else {
        return Err(format!("span-unknown-file {code} | {what} names file {:?}", span.file));
    };
    let len = source.bytes.len();
    if span.start > span.end || span.end > len {
        return Err(format!("span-out-of-bounds {code} | {what} {}..{} in a source of {len} bytes", span.start, span.end));
    }
    // Coordinates of an invalid UTF-8 source are not defined beyond the first error.
    let Ok(text) = std::str::from_utf8(source.bytes) else { return Ok(()) };
    if !text.is_char_boundary(span.start) || !text.is_char_boundary(span.end) {
        return Err(format!("span-not-char-boundary {code} | {what} {}..{}", span.start, span.end));
    }
    let start = position(text, span.start);
    let end = position(text, span.end);
    if (span.line, span.col) != start || (span.end_line, span.end_col) != end {
        return Err(format!(
            "span-coordinates {code} | {what} {}..{} reports {}:{}-{}:{}, offsets give {}:{}-{}:{}",
            span.start, span.end, span.line, span.col, span.end_line, span.end_col, start.0, start.1, end.0, end.1));
    }
    Ok(())
}

/// "All diagnostics of a run are reported, in source order" (§8.4): for diagnostics of a single
/// file, span starts never decrease.
pub fn check_source_order(diagnostics: &[Diagnostic]) -> Result<(), String> {
    for pair in diagnostics.windows(2) {
        if pair[0].span.file == pair[1].span.file && pair[1].span.start < pair[0].span.start {
            return Err(format!("diagnostic-order {} {} | {} at {} is reported before {} at {}", pair[0].code, pair[1].code,
                pair[0].code, pair[0].span.start, pair[1].code, pair[1].span.start));
        }
    }
    Ok(())
}

/// The 1-based line and Unicode-scalar column of a byte offset.
pub fn position(text: &str, offset: usize) -> (usize, usize) {
    let prefix = &text[..offset];
    let line = 1 + prefix.bytes().filter(|&b| b == b'\n').count();
    let line_start = prefix.rfind('\n').map_or(0, |i| i + 1);
    (line, 1 + prefix[line_start..].chars().count())
}

/// A behavioral signature: the stage an input reached and the set of codes it produced. New
/// signatures keep a mutant in the fuzzing pool (a coverage substitute without instrumentation).
/// The stage is the top byte, see [`stage_of`].
pub fn signature(stage: u8, diagnostics: &[Diagnostic]) -> u64 {
    let mut codes: Vec<&str> = diagnostics.iter().map(|d| d.code).collect();
    codes.sort_unstable();
    codes.dedup();
    let mut bytes = vec![stage];
    for code in codes {
        bytes.extend_from_slice(code.as_bytes());
        bytes.push(0);
    }
    (crate::mutate::fnv1a(&bytes) & 0x00ff_ffff_ffff_ffff) | (u64::from(stage) << 56)
}

/// The stage recorded in a signature.
pub fn stage_of(signature: u64) -> u8 { (signature >> 56) as u8 }

pub fn has_errors(diagnostics: &[Diagnostic]) -> bool {
    diagnostics.iter().any(|d| d.severity == zorn_syntax::diag::Severity::Error)
}

pub fn codes(diagnostics: &[Diagnostic]) -> Vec<&'static str> { diagnostics.iter().map(|d| d.code).collect() }
