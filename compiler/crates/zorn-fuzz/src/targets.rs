//! The fuzz targets. Each takes raw bytes and returns `Err` when a property is violated; a panic
//! is caught by the runner. The internal `*_signature` forms also return a behavioral signature
//! that the runner uses to keep interesting mutants.
//!
//! Error messages have the form `<key> | <details>`; the key classifies the finding.

use zorn_check::{Options, Platform, check_program};
use zorn_ir::ProgramIr;
use zorn_syntax::{Diagnostic, FileKind, fmt_program, lex, parse_expr, parse_program, parse_stmts};
use serde_json::Value;

use crate::mutate::{Mutator, Rng, fnv1a};
use crate::props::{Source, check_diagnostics, check_source_order, codes, front_end_registry, has_errors, signature};

/// The label every fuzz input carries in its diagnostics.
pub const LABEL: &str = "fuzz.zorn";

fn input_source(input: &[u8]) -> [Source<'_>; 1] { [Source { label: LABEL, bytes: input }] }

/// `syntax`: the lexer, the program/statement/expression parsers and the formatter.
pub fn syntax(input: &[u8]) -> Result<(), String> { syntax_signature(input).map(drop) }

pub fn syntax_signature(input: &[u8]) -> Result<u64, String> {
    let sources = input_source(input);
    let registry = [zorn_syntax::DIAG_CODES];
    let (tokens, diagnostics) = lex(input, LABEL);
    for token in &tokens {
        if token.span.start > token.span.end || token.span.end > input.len() {
            return Err(format!("token-span-out-of-bounds | {:?} at {}..{} in {} bytes",
                token.kind, token.span.start, token.span.end, input.len()));
        }
    }
    check_diagnostics(&diagnostics, &sources, &registry).map_err(|e| format!("lex {e}"))?;

    for (entry, diagnostics) in [("parse_stmts", parse_stmts(input, LABEL).1), ("parse_expr", parse_expr(input, LABEL).1)] {
        check_diagnostics(&diagnostics, &sources, &registry).map_err(|e| format!("{entry} {e}"))?;
    }

    let (program, diagnostics) = parse_program(input, LABEL);
    check_diagnostics(&diagnostics, &sources, &registry).map_err(|e| format!("parse {e}"))?;
    check_source_order(&diagnostics).map_err(|e| format!("parse {e}"))?;
    // zorn-syntax's own mutation test asserts this pairing.
    if program.is_some() != diagnostics.is_empty() {
        return Err(format!("parse-result-pairing | program {} with diagnostics {:?}",
            if program.is_some() { "returned" } else { "missing" }, codes(&diagnostics)));
    }
    let Some(program) = program else { return Ok(signature(0, &diagnostics)) };

    // DESIGN.md §2 layer 2: parse → format → parse is lossless and `fmt` is idempotent. This is
    // the guarantee `zorn-syntax/tests/roundtrip.rs` asserts: equal AST and identical second format.
    let formatted = fmt_program(&program);
    let (reparsed, diagnostics) = parse_program(&formatted, LABEL);
    let Some(reparsed) = reparsed.filter(|_| diagnostics.is_empty()) else {
        return Err(format!("fmt-reparse | canonical output does not parse: {:?}", codes(&diagnostics)));
    };
    if reparsed != program {
        return Err("fmt-ast | canonical output parses to a different AST".into());
    }
    if fmt_program(&reparsed) != formatted {
        return Err("fmt-idempotent | formatting the canonical output changes it".into());
    }
    Ok(signature(1, &[]))
}

/// The result of the `check` pipeline of `zorn-cli/src/pipeline.rs`.
struct Checked {
    stage: u8,
    diagnostics: Vec<Diagnostic>,
    ir: Option<ProgramIr>,
}

/// Mirrors `pipeline::parse_bytes` followed by `pipeline::check` for a single file.
fn check_pipeline(input: &[u8]) -> Checked {
    let (ast, diagnostics) = parse_program(input, LABEL);
    let Some(ast) = ast.filter(|_| !has_errors(&diagnostics)) else {
        return Checked { stage: 0, diagnostics, ir: None };
    };
    // The CLI reports E_FILE_KIND itself for a patch given to `check`.
    if !matches!(ast.kind, FileKind::Program(_)) { return Checked { stage: 1, diagnostics, ir: None }; }
    let (mut ir, mut diagnostics) = zorn_ir::lower(ast);
    if has_errors(&diagnostics) { return Checked { stage: 2, diagnostics, ir: None }; }
    diagnostics.extend(check_program(&mut ir, Platform::base(), &Options::default()));
    let ok = !has_errors(&diagnostics);
    Checked { stage: if ok { 4 } else { 3 }, diagnostics, ir: ok.then_some(ir) }
}

fn diagnostics_json(diagnostics: &[Diagnostic]) -> String {
    serde_json::to_string(diagnostics).unwrap_or_else(|e| format!("<unserializable: {e}>"))
}

/// `check`: parse, lower and verify a complete program.
pub fn check(input: &[u8]) -> Result<(), String> { check_signature(input).map(drop) }

pub fn check_signature(input: &[u8]) -> Result<u64, String> {
    let first = check_pipeline(input);
    check_diagnostics(&first.diagnostics, &input_source(input), &front_end_registry())?;
    check_source_order(&first.diagnostics)?;
    let second = check_pipeline(input);
    if diagnostics_json(&first.diagnostics) != diagnostics_json(&second.diagnostics) {
        return Err(format!("nondeterministic-diagnostics | {:?} then {:?}", codes(&first.diagnostics), codes(&second.diagnostics)));
    }
    if first.ir != second.ir {
        return Err("nondeterministic-ir | checking the same program twice elaborates different IR".into());
    }
    Ok(signature(first.stage, &first.diagnostics))
}

/// `ir`: the canonical IR of a verified program is stable and survives `zorn_ir::parse`; mutated
/// `ir.json` never panics the decoder, and whatever it accepts re-emits canonically.
pub fn ir(input: &[u8]) -> Result<(), String> { ir_signature(input).map(drop) }

pub fn ir_signature(input: &[u8]) -> Result<u64, String> {
    let checked = check_pipeline(input);
    check_diagnostics(&checked.diagnostics, &input_source(input), &front_end_registry())?;
    let Some(ir) = checked.ir else { return Ok(signature(checked.stage, &checked.diagnostics)) };
    // `pipeline::finalize` reports this as E_INTERNAL: a verified program always finalizes.
    let first = zorn_ir::finalize(&ir, None).map_err(|e| format!("finalize-verified | {e}"))?;
    let second = zorn_ir::finalize(&ir, None).map_err(|e| format!("finalize-verified | second run: {e}"))?;
    if first.ir_json != second.ir_json || first.ir_hash != second.ir_hash {
        return Err("finalize-nondeterministic | two finalizations differ".into());
    }
    match zorn_ir::emit(&ir) {
        Ok(bytes) if bytes == first.ir_json => {}
        Ok(_) => return Err("emit-differs | emit and finalize produce different ir.json".into()),
        Err(e) => return Err(format!("emit-verified | {e}")),
    }
    // The CLI rebuilds a live program from the ir.json a host returns (pipeline::Live).
    let parsed = zorn_ir::parse(&first.ir_json).map_err(|e| format!("ir-parse-canonical | {e}"))?;
    let again = zorn_ir::finalize(&parsed, None).map_err(|e| format!("ir-parse-finalize | {e}"))?;
    if again.ir_hash != first.ir_hash || again.ir_json != first.ir_json {
        return Err("ir-roundtrip-hash | parse(ir.json) finalizes to a different ir_hash".into());
    }
    // DESIGN.md §2: `zorn fmt` of a file and `zorn source` of its process are identical.
    if again.source != first.source {
        return Err("ir-roundtrip-source | the decoded program renders different source".into());
    }

    let mut rng = Rng::new(fnv1a(input));
    let mutator = Mutator { dictionary: ir_dictionary(), max_len: first.ir_json.len() * 2 + 64 };
    for _ in 0..4 {
        let mutant = if rng.chance(2) {
            mutator.mutate(&mut rng, &first.ir_json, &[])
        } else {
            structural_mutation(&mut rng, &first.ir_json).unwrap_or_else(|| mutator.mutate(&mut rng, &first.ir_json, &[]))
        };
        decode_mutant(&mutant)?;
    }
    Ok(signature(5, &checked.diagnostics))
}

fn ir_dictionary() -> Vec<String> {
    ["{", "}", "[", "]", ",", ":", "\"", "null", "true", "false", "0", "-1", "1e3", "1.5", "18446744073709551616",
        "\"i64\"", "\"u8\"", "\"str\"", "\"void\"", "\"\\u0000\"", "\"\\n\"", "\"\"", "{}", "[]", "\"kind\"",
        "\"name\"", "\"type\"", "\"zorn\""]
        .iter().map(|s| (*s).to_string()).collect()
}

fn decode_mutant(mutant: &[u8]) -> Result<(), String> {
    let Ok(decoded) = zorn_ir::parse(mutant) else { return Ok(()) };
    let emitted = zorn_ir::emit(&decoded).map_err(|e| format!("ir-mutant-emit | accepted IR cannot be emitted: {e}"))?;
    let reparsed = zorn_ir::parse(&emitted).map_err(|e| format!("ir-mutant-reparse | re-emitted IR is rejected: {e}"))?;
    if zorn_ir::emit(&reparsed).ok().as_deref() != Some(emitted.as_slice()) {
        return Err("ir-mutant-unstable | accepted IR does not re-emit to the same bytes".into());
    }
    if decoded.expression_types.iter().all(Option::is_some)
        && let (Ok(a), Ok(b)) = (zorn_ir::finalize(&decoded, None), zorn_ir::finalize(&reparsed, None))
        && a.ir_hash != b.ir_hash
    {
        return Err("ir-mutant-hash | accepted IR finalizes to different hashes".into());
    }
    Ok(())
}

/// Changes one node of the JSON tree: a scalar, a key or an array element.
fn structural_mutation(rng: &mut Rng, json: &[u8]) -> Option<Vec<u8>> {
    let mut value: Value = serde_json::from_slice(json).ok()?;
    let mut count = 0usize;
    count_nodes(&value, &mut count);
    let target = rng.below(count);
    let mut index = 0usize;
    mutate_node(&mut value, target, &mut index, rng);
    serde_json::to_vec(&value).ok()
}

fn count_nodes(value: &Value, count: &mut usize) {
    *count += 1;
    match value {
        Value::Array(items) => items.iter().for_each(|v| count_nodes(v, count)),
        Value::Object(map) => map.values().for_each(|v| count_nodes(v, count)),
        _ => {}
    }
}

fn mutate_node(value: &mut Value, target: usize, index: &mut usize, rng: &mut Rng) -> bool {
    if *index == target {
        match value {
            Value::Array(items) if !items.is_empty() => match rng.below(3) {
                0 => { let i = rng.below(items.len()); items.remove(i); }
                1 => { let i = rng.below(items.len()); let copy = items[i].clone(); items.insert(i, copy); }
                _ => { let (i, j) = (rng.below(items.len()), rng.below(items.len())); items.swap(i, j); }
            },
            Value::Object(map) if !map.is_empty() => {
                let keys: Vec<String> = map.keys().cloned().collect();
                let key = rng.pick(&keys).clone();
                if rng.chance(2) {
                    map.remove(&key);
                } else if let Some(v) = map.remove(&key) {
                    map.insert(format!("{key}_"), v);
                }
            }
            Value::String(s) => *s = rng.pick(&["", "i64", "u8", "Option<i64>", "[u8; 0]", "S", "x\ny", "é", "void", "str"]).to_string(),
            Value::Number(_) => *value = serde_json::json!(*rng.pick(&[0i64, 1, -1, 255, 256, i64::MAX, i64::MIN])),
            Value::Bool(b) => *b = !*b,
            _ => *value = if rng.chance(2) { Value::Null } else { Value::String(String::new()) },
        }
        return true;
    }
    *index += 1;
    match value {
        Value::Array(items) => items.iter_mut().any(|v| mutate_node(v, target, index, rng)),
        Value::Object(map) => map.values_mut().any(|v| mutate_node(v, target, index, rng)),
        _ => false,
    }
}
