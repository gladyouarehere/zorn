//! Native stack qualification of the final object (DESIGN.md §6 "Native stack qualification",
//! §7.4, amendment A28).
//!
//! The object is compiled once, with `-fstack-usage` added (it changes no code). Two inputs are read
//! back from that exact build: the compiler's per-function frame report (`*.su`) and the call graph
//! of the final object, disassembled from its machine code with GNU `objdump`. For every checked
//! activation (a generated function that samples its frame address with `zorn_stack_check` at entry)
//! two distances must fit `F = 256 KiB`: from its sampled frame address to its lowest native stack
//! access, and to the frame address of the next checked callee. Both are bounded by
//!
//! ```text
//! frame(f) + return address + saved frame pointer + red zone + path(f)
//! path(u) = max over unchecked direct callees v of u: frame(v) + call overhead + path(v)
//! ```
//!
//! *Unchecked* functions are the ones that do not renew the bound: header helpers the compiler kept
//! out of line, destruction helpers, and partial-inlining clones (`f.part.0` may lack the entry
//! check that partial inlining moved into the caller). GCC's IPA clones of a checked function
//! (`f.isra.0`, `f.constprop.1`) copy its whole body, entry check included, and renew the bound
//! like `f`. Checked callees end a path. The edges are the direct
//! calls and tail jumps of the machine code, so a recursive cycle of unchecked functions is
//! rejected rather than assumed away.
//!
//! What the graph does not contain is accounted for separately:
//! - calls to the allow-listed libc symbols and indirect calls (through `ctx->api` and
//!   `ctx->imports`) are native services, bounded by the host profile's `H` (§7.4), not by `F`;
//! - an indirect call could reach a local function only if its address is taken, so every
//!   generated function whose address appears in code or in a relocation must be checked;
//! - code outside the generated translation unit (the toolchain's start-up files) has no
//!   stack-usage entry and must not be reachable from a checked activation.
//!
//! A report entry with unbounded dynamic usage, a missing report, an unresolved or unexpected call
//! target, an unchecked cycle, or a bound above `F` fails with `E_CC_FAILED`; nothing is inferred
//! from source layouts.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

use serde_json::json;

use crate::CodegenError;
use crate::bundle::SYMBOL_ALLOW_LIST;

/// `F`, the admission ceiling of one checked frame and of the descent to the next check.
pub const FRAME_LIMIT: u64 = 256 * 1024;

/// ABI costs of the x86-64 System V profile.
const RETURN_ADDRESS: u64 = 8;
const SAVED_FRAME_POINTER: u64 = 8;
const RED_ZONE: u64 = 128;
/// Return address plus alignment padding of each unchecked call.
const CALL_OVERHEAD: u64 = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameBound {
    pub function: String,
    /// Bytes reported by the compiler for this function's frame.
    pub frame: u64,
    /// For a checked activation, the upper bound of both distances of §6. For an unchecked
    /// function, the stack a call to it may add below its caller: its frame, the call overhead
    /// and its own longest unchecked path.
    pub bound: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackReport {
    pub profile: String,
    pub limit: u64,
    /// Checked activations that remain out of line.
    pub checked: Vec<FrameBound>,
    /// Unchecked functions reachable from a checked activation without passing another check.
    pub unchecked: Vec<FrameBound>,
    /// The longest chain of unchecked calls below any checked activation.
    pub unchecked_path: u64,
    pub max_bound: u64,
    /// Native services called directly (allow-listed libc symbols); bounded by `H`.
    pub native_calls: Vec<String>,
    /// What this bound does not establish by itself; each item is an obligation elsewhere.
    pub not_covered: Vec<&'static str>,
}

/// Parts of §6 qualification that the object's stack-usage data and call graph cannot establish.
pub const NOT_COVERED: &[&str] = &[
    "native services (host API, platform imports, memcpy/memmove/memset/memcmp, __stack_chk_fail) are bounded by the host profile H, not by this object",
    "that each checked activation, and each IPA clone (.isra/.constprop) of one, samples its frame address before its own frame accesses is known from code generation, not read back from machine code",
    "the guard's dispatch frame before the first wrapper belongs to the host profile",
];

impl StackReport {
    pub fn to_json(&self) -> serde_json::Value {
        let rows = |v: &[FrameBound]| v.iter().map(|f| json!({"function": f.function, "frame": f.frame, "bound": f.bound})).collect::<Vec<_>>();
        json!({"profile": self.profile, "limit": self.limit, "max_bound": self.max_bound,
            "unchecked_path": self.unchecked_path, "checked": rows(&self.checked), "unchecked": rows(&self.unchecked),
            "native_calls": self.native_calls, "not_covered": self.not_covered})
    }
}

fn failed(message: String, details: serde_json::Value) -> CodegenError {
    CodegenError::new("E_CC_FAILED", message, details)
}

/// A function of the final object, with the compiler's cold partitions (`f.cold`) folded in: they
/// run on `f`'s frame.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Function {
    /// Local functions it calls or tail-jumps to.
    pub calls: BTreeSet<String>,
    /// External symbols it calls or tail-jumps to through the PLT.
    pub external: BTreeSet<String>,
    /// Whether it makes an indirect call or jump.
    pub indirect: bool,
    /// Branches the analysis cannot follow; fatal once the function is reachable.
    pub unresolved: Vec<String>,
}

/// The direct call graph of a final object.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CallGraph {
    pub functions: BTreeMap<String, Function>,
    /// Local functions whose address is materialised in code or stored by a relocation.
    pub address_taken: BTreeSet<String>,
}

/// `f.cold` and `f.cold.3` are parts of `f`.
fn owner(symbol: &str) -> &str {
    if let Some(i) = symbol.rfind(".cold") {
        let rest = &symbol[i + 5..];
        if rest.is_empty() || (rest.len() > 1 && rest.starts_with('.') && rest[1..].bytes().all(|b| b.is_ascii_digit())) {
            return &symbol[..i];
        }
    }
    symbol
}

/// Splits `name+0x40` into the name and whether there is an offset.
fn split_offset(target: &str) -> (&str, bool) {
    match target.rfind("+0x") {
        Some(i) => (&target[..i], true),
        None => (target, false),
    }
}

fn is_hex(s: &str) -> bool { !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit()) }

/// Instruction prefixes objdump prints before the mnemonic.
const PREFIXES: &[&str] = &["notrack", "bnd", "cs", "ds", "data16", "addr32", "rex", "rex.W"];

impl CallGraph {
    /// Builds the graph from `objdump -d -w --no-show-raw-insn` and `objdump -R -w` output.
    pub fn from_objdump(disassembly: &str, relocations: &str) -> CallGraph {
        struct Branch { from: String, call: bool, target: Option<String>, text: String }
        let mut graph = CallGraph::default();
        let mut starts: BTreeMap<u64, String> = BTreeMap::new();
        let mut symbols: BTreeSet<String> = BTreeSet::new();
        let mut branches = Vec::new();
        let mut references: Vec<String> = Vec::new();
        let mut current: Option<String> = None;
        for line in disassembly.lines() {
            // A symbol header: `0000000000001120 <zorn_g_check_invariants>:`.
            if let Some((addr, rest)) = line.split_once(' ')
                && is_hex(addr)
                && let Some(name) = rest.strip_prefix('<').and_then(|r| r.strip_suffix(">:"))
                && let Ok(addr) = u64::from_str_radix(addr, 16)
            {
                let own = owner(name).to_string();
                symbols.insert(name.to_string());
                starts.insert(addr, own.clone());
                if !own.contains('@') { graph.functions.entry(own.clone()).or_default(); }
                current = Some(own);
                continue;
            }
            if line.starts_with("Disassembly of section") { current = None; continue; }
            // An instruction: `    111b:\tcall   10f0 <zorn_trap>`.
            let Some(from) = current.as_ref().filter(|f| !f.contains('@')) else { continue };
            let Some((addr, insn)) = line.trim_start().split_once(":\t") else { continue };
            if !is_hex(addr) { continue; }
            let mut tokens = insn.split_whitespace().peekable();
            while tokens.peek().is_some_and(|t| PREFIXES.contains(t)) { tokens.next(); }
            let Some(mnemonic) = tokens.next() else { continue };
            let operand = tokens.next().unwrap_or("");
            let target = insn.rfind('<').and_then(|i| insn[i + 1..].find('>').map(|j| insn[i + 1..i + 1 + j].to_string()));
            let call = mnemonic.starts_with("call");
            if call || mnemonic.starts_with('j') || mnemonic.starts_with("loop") {
                if operand.starts_with('*') {
                    graph.functions.get_mut(from).expect("header seen").indirect = true;
                } else {
                    branches.push(Branch { from: from.clone(), call, target, text: insn.trim().to_string() });
                }
            } else if let Some(t) = target && !split_offset(&t).1 {
                references.push(t);
            }
        }
        for b in branches {
            let f = graph.functions.get_mut(&b.from).expect("header seen");
            let Some(target) = b.target else {
                f.unresolved.push(format!("{}: no target symbol", b.text));
                continue;
            };
            let (name, offset) = split_offset(&target);
            if let Some((sym, _)) = name.split_once('@') {
                if offset || !name.ends_with("@plt") {
                    f.unresolved.push(format!("{}: {name} is not a PLT entry", b.text));
                } else {
                    f.external.insert(sym.to_string());
                }
                continue;
            }
            if !symbols.contains(name) {
                f.unresolved.push(format!("{}: {name} is not a function", b.text));
                continue;
            }
            let to = owner(name);
            if to == b.from {
                // Within the function (loops, its cold part); only a call to its own entry recurses.
                if b.call && !offset && name == to { f.calls.insert(to.to_string()); }
                continue;
            }
            if offset || name != to {
                f.unresolved.push(format!("{}: branches into the middle of {to}", b.text));
                continue;
            }
            f.calls.insert(to.to_string());
        }
        for r in references {
            if symbols.contains(&r) && !r.contains('@') { graph.address_taken.insert(owner(&r).to_string()); }
        }
        for line in relocations.lines() {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() >= 3 && cols[1].ends_with("_RELATIVE")
                && let Some(hex) = cols[2].strip_prefix("*ABS*+0x")
                && let Ok(addr) = u64::from_str_radix(hex, 16)
                && let Some(f) = starts.get(&addr)
                && !f.contains('@')
            {
                graph.address_taken.insert(f.clone());
            }
        }
        graph
    }

    /// Disassembles `object` with GNU objdump.
    pub fn read(object: &Path) -> Result<CallGraph, CodegenError> {
        let run = |args: &[&str]| -> Result<String, CodegenError> {
            let out = Command::new("objdump").args(args).arg(object).output()
                .map_err(|e| failed(format!("cannot run objdump ({e}); the call edges of the final object, and so its native stack bound, are unproved"),
                    json!({"tool": "objdump"})))?;
            if !out.status.success() {
                return Err(failed("objdump cannot read the final object; its native stack bound is unproved".into(),
                    json!({"tool": "objdump", "output": String::from_utf8_lossy(&out.stderr)})));
            }
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        };
        let disassembly = run(&["-d", "-w", "--no-show-raw-insn"])?;
        let relocations = run(&["-R", "-w"])?;
        Ok(CallGraph::from_objdump(&disassembly, &relocations))
    }
}

/// Reads the `-fstack-usage` reports (`*.su`) in `dir` as sorted (function, frame bytes) pairs.
pub fn read_stack_usage(dir: &Path, profile: &str) -> Result<Vec<(String, u64)>, CodegenError> {
    let mut reports: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| failed(format!("cannot read the build directory: {e}"), json!({})))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "su"))
        .collect();
    reports.sort();
    if reports.is_empty() {
        return Err(failed("the C compiler wrote no stack-usage report; the native stack bound is unproved".into(),
            json!({"profile": profile})));
    }
    let mut frames = Vec::new();
    for path in &reports {
        let text = std::fs::read_to_string(path).map_err(|e| failed(format!("cannot read {}: {e}", path.display()), json!({})))?;
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let mut cols = line.split('\t');
            let (Some(location), Some(size), Some(qualifier)) = (cols.next(), cols.next(), cols.next()) else {
                return Err(failed(format!("unreadable stack-usage line: {line}"), json!({"line": line})));
            };
            let name = location.rsplit(':').next().unwrap_or(location).trim().to_string();
            let size: u64 = size.trim().parse().map_err(|_| failed(format!("unreadable stack size: {line}"), json!({"line": line})))?;
            match qualifier.trim() {
                "static" | "dynamic,bounded" => {}
                other => return Err(failed(format!("{name} has {other} stack usage; its native stack bound is unproved"),
                    json!({"function": name, "qualifier": other, "profile": profile}))),
            }
            frames.push((name, size));
        }
    }
    frames.sort();
    frames.dedup();
    Ok(frames)
}

/// Qualifies the final object `object`, whose `-fstack-usage` reports (`*.su`) are in `dir`.
pub fn qualify_stack(dir: &Path, object: &Path, checked: &[String], profile: &str) -> Result<StackReport, CodegenError> {
    let frames = read_stack_usage(dir, profile)?;
    let graph = CallGraph::read(object)?;
    qualify_graph(&frames, &graph, checked, profile)
}

#[derive(Clone, Copy, PartialEq)]
enum Mark { Active, Done(u64) }

/// The depth-first walk over unchecked functions below the checked activations.
struct Walk<'a> {
    graph: &'a CallGraph,
    frames: BTreeMap<&'a str, u64>,
    checked: BTreeSet<&'a str>,
    profile: &'a str,
    marks: BTreeMap<String, Mark>,
    /// The current chain, from a checked activation down.
    chain: Vec<String>,
    native: BTreeSet<String>,
}

/// Whether `symbol` renews the bound: a checked function, or an IPA clone of one
/// (`f.isra.0`, `f.constprop.1`, `f.isra.0.constprop.0`); never a `.part` clone.
fn renews(checked: &BTreeSet<&str>, symbol: &str) -> bool {
    let mut name = symbol;
    loop {
        if checked.contains(name) { return true; }
        let Some((rest, n)) = name.rsplit_once('.') else { return false };
        if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) { return false; }
        match rest.rsplit_once('.') {
            Some((base, "isra" | "constprop")) => name = base,
            _ => return false,
        }
    }
}

impl Walk<'_> {
    /// The reported frame of a symbol. GCC names clones without their numbers in the report
    /// (`f.isra` for the symbol `f.isra.0`, `f.constprop.isra` for `f.constprop.0.isra.0`); clones
    /// sharing a report name get the larger frame.
    fn frame(&self, symbol: &str) -> Option<u64> {
        let numbered = |c: &str| !c.is_empty() && c.bytes().all(|b| b.is_ascii_digit());
        self.frames.get(symbol).copied().or_else(|| {
            let (base, n) = symbol.rsplit_once('.')?;
            if !numbered(n) { return None; }
            self.frames.get(base).copied().or_else(|| {
                let mut parts = symbol.split('.');
                let name = parts.next()?;
                let suffix: Vec<&str> = parts.filter(|c| !numbered(c)).collect();
                self.frames.get([name].into_iter().chain(suffix).collect::<Vec<_>>().join(".").as_str()).copied()
            })
        })
    }

    /// The stack that the unchecked callees of `f` may add below its frame.
    fn below(&mut self, f: &str) -> Result<u64, CodegenError> {
        let graph = self.graph;
        let node = &graph.functions[f];
        if let Some(why) = node.unresolved.first() {
            return Err(failed(format!("{f} has a branch the stack bound cannot follow: {why}"),
                json!({"function": f, "unresolved": node.unresolved, "chain": self.chain, "profile": self.profile})));
        }
        let bad: Vec<&String> = node.external.iter().filter(|s| !SYMBOL_ALLOW_LIST.contains(&s.as_str())).collect();
        if !bad.is_empty() {
            return Err(failed(format!("{f} calls native code outside the allow-list"),
                json!({"function": f, "external": bad, "allowed": SYMBOL_ALLOW_LIST, "profile": self.profile})));
        }
        self.native.extend(node.external.iter().cloned());
        let mut deepest = 0;
        for callee in &node.calls {
            if renews(&self.checked, callee) { continue; }
            deepest = deepest.max(self.path(callee)?);
        }
        Ok(deepest)
    }

    /// The stack that a call to the unchecked function `u` may add.
    fn path(&mut self, u: &str) -> Result<u64, CodegenError> {
        match self.marks.get(u) {
            Some(Mark::Done(p)) => return Ok(*p),
            Some(Mark::Active) => {
                let at = self.chain.iter().position(|s| s == u).unwrap_or(0);
                let mut cycle = self.chain[at..].to_vec();
                cycle.push(u.to_string());
                return Err(failed(format!("unchecked functions call each other recursively: {}", cycle.join(" -> ")),
                    json!({"cycle": cycle, "profile": self.profile})));
            }
            None => {}
        }
        let Some(frame) = self.frame(u) else {
            return Err(failed(format!("{u} is reachable from a checked activation but has no stack-usage entry"),
                json!({"function": u, "chain": self.chain, "profile": self.profile})));
        };
        self.marks.insert(u.to_string(), Mark::Active);
        self.chain.push(u.to_string());
        let below = self.below(u)?;
        self.chain.pop();
        let p = frame + CALL_OVERHEAD + below;
        self.marks.insert(u.to_string(), Mark::Done(p));
        Ok(p)
    }
}

/// The bound of §6 from the frame report and the call graph of the same object.
pub fn qualify_graph(frames: &[(String, u64)], graph: &CallGraph, checked: &[String], profile: &str) -> Result<StackReport, CodegenError> {
    let mut by_name: BTreeMap<&str, u64> = BTreeMap::new();
    for (name, size) in frames {
        let e = by_name.entry(name.as_str()).or_insert(0);
        *e = (*e).max(*size);
    }
    let mut walk = Walk { graph, frames: by_name, checked: checked.iter().map(String::as_str).collect(), profile,
        marks: BTreeMap::new(), chain: Vec::new(), native: BTreeSet::new() };

    let roots: Vec<&str> = graph.functions.keys().map(String::as_str).filter(|f| renews(&walk.checked, f)).collect();
    if roots.is_empty() {
        return Err(failed("no checked activation appears in the final object".into(), json!({"profile": profile})));
    }
    for (name, _) in frames {
        if walk.checked.contains(name.as_str()) && !graph.functions.contains_key(name) {
            return Err(failed(format!("checked activation {name} has a stack-usage entry but no code of its own in the final object"),
                json!({"function": name, "profile": profile})));
        }
    }
    // A generated function reached through a stored address must renew the bound itself.
    for f in &graph.address_taken {
        if !renews(&walk.checked, f) && walk.frame(f).is_some() {
            return Err(failed(format!("the address of unchecked function {f} is taken; an indirect call to it is unbounded"),
                json!({"function": f, "profile": profile})));
        }
    }

    let mut report = StackReport { profile: profile.into(), limit: FRAME_LIMIT, checked: Vec::new(), unchecked: Vec::new(),
        unchecked_path: 0, max_bound: 0, native_calls: Vec::new(), not_covered: NOT_COVERED.to_vec() };
    for f in roots {
        let Some(frame) = walk.frame(f) else {
            return Err(failed(format!("checked activation {f} has no stack-usage entry"), json!({"function": f, "profile": profile})));
        };
        walk.chain = vec![f.to_string()];
        let below = walk.below(f)?;
        report.unchecked_path = report.unchecked_path.max(below);
        let bound = frame + RETURN_ADDRESS + SAVED_FRAME_POINTER + RED_ZONE + below;
        report.max_bound = report.max_bound.max(bound);
        if bound > FRAME_LIMIT {
            return Err(failed(format!("{f} may use {bound} bytes of native stack between two checks; the limit is {FRAME_LIMIT}"),
                json!({"function": f, "bound": bound, "limit": FRAME_LIMIT, "profile": profile})));
        }
        report.checked.push(FrameBound { function: f.to_string(), frame, bound });
    }
    for (name, mark) in &walk.marks {
        if let Mark::Done(p) = mark {
            report.unchecked.push(FrameBound { function: name.clone(), frame: walk.frame(name).unwrap_or(0), bound: *p });
        }
    }
    report.native_calls = walk.native.into_iter().collect();
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "\ncell.so:     file format elf64-x86-64\n\n\nDisassembly of section .text:\n\n";

    fn graph(body: &str) -> CallGraph { CallGraph::from_objdump(&format!("{HEAD}{body}"), "") }

    fn frames(v: &[(&str, u64)]) -> Vec<(String, u64)> { v.iter().map(|(n, s)| (n.to_string(), *s)).collect() }

    fn names(v: &[&str]) -> Vec<String> { v.iter().map(|s| s.to_string()).collect() }

    fn set(v: &[&str]) -> BTreeSet<String> { v.iter().map(|s| s.to_string()).collect() }

    #[test]
    fn edges_tail_calls_and_cold_parts() {
        let g = graph("\
0000000000001000 <memcpy@plt>:
    1000:\tjmp    *0x2fe2(%rip)        # 3fe8 <memcpy@GLIBC_2.14>

0000000000001100 <f>:
    1100:\tendbr64
    1104:\tcall   1200 <h>
    1109:\tje     1300 <f.cold>
    110b:\tcall   1000 <memcpy@plt>
    1110:\tcall   *0x10(%rax)
    1113:\tnotrack jmp *%rax
    1116:\tjmp    1250 <g>
    111b:\tjmp    1104 <f+0x4>

0000000000001200 <h>:
    1200:\tlea    -0x107(%rip),%rax        # 1100 <f>
    1207:\tret

0000000000001250 <g>:
    1250:\tret

0000000000001300 <f.cold>:
    1300:\tcall   1250 <g>
    1305:\tjmp    1109 <f+0x9>
");
        let f = &g.functions["f"];
        assert_eq!(f.calls, set(&["g", "h"]));
        assert_eq!(f.external, set(&["memcpy"]));
        assert!(f.indirect && f.unresolved.is_empty(), "{f:?}");
        assert!(!g.functions.contains_key("f.cold") && !g.functions.contains_key("memcpy@plt"));
        assert_eq!(g.address_taken, set(&["f"]));
    }

    #[test]
    fn longest_path_replaces_the_sum() {
        // f -> a -> b and f -> c: the deepest chain is a + b, not a + b + c.
        let g = graph("\
0000000000001000 <f>:
    1000:\tcall   1100 <a>
    1005:\tcall   1300 <c>
0000000000001100 <a>:
    1100:\tcall   1200 <b>
0000000000001200 <b>:
    1200:\tret
0000000000001300 <c>:
    1300:\tret
0000000000001400 <unreached>:
    1400:\tret
");
        let fr = frames(&[("f", 48), ("a", 100), ("b", 200), ("c", 250), ("unreached", 9000)]);
        let r = qualify_graph(&fr, &g, &names(&["f"]), "t").unwrap();
        assert_eq!(r.unchecked_path, 100 + 16 + 200 + 16);
        assert_eq!(r.checked[0].bound, 48 + 8 + 8 + 128 + 332);
        assert_eq!(r.unchecked.iter().map(|u| u.function.as_str()).collect::<Vec<_>>(), ["a", "b", "c"]);
    }

    #[test]
    fn checked_callees_end_a_path_and_may_recurse() {
        let g = graph("\
0000000000001000 <f>:
    1000:\tcall   1000 <f>
    1005:\tcall   1100 <f.part.0>
0000000000001100 <f.part.0>:
    1100:\tcall   1000 <f>
");
        let r = qualify_graph(&frames(&[("f", 32), ("f.part.0", 64)]), &g, &names(&["f"]), "t").unwrap();
        assert_eq!(r.unchecked_path, 64 + 16);
    }

    #[test]
    fn ipa_clones_renew_the_bound_but_partial_clones_do_not() {
        let g = graph("\
0000000000001000 <f>:
    1000:\tcall   1100 <f.isra.0>
0000000000001100 <f.isra.0>:
    1100:\tcall   1100 <f.isra.0>
    1105:\tcall   1200 <f.constprop.0.isra.0>
0000000000001200 <f.constprop.0.isra.0>:
    1200:\tcall   1300 <f.isra.0.part.0>
0000000000001300 <f.isra.0.part.0>:
    1300:\tcall   1300 <f.isra.0.part.0>
");
        let fr = frames(&[("f", 32), ("f.isra", 48), ("f.constprop.0.isra", 64), ("f.isra.0.part.0", 16)]);
        let e = qualify_graph(&fr, &g, &names(&["f"]), "t").unwrap_err();
        assert_eq!(e.details["cycle"], json!(["f.isra.0.part.0", "f.isra.0.part.0"]));
        let checked = BTreeSet::from(["f"]);
        assert!(renews(&checked, "f.isra.0") && renews(&checked, "f.constprop.12") && renews(&checked, "f.constprop.0.isra.0"));
        assert!(!renews(&checked, "f.part.0") && !renews(&checked, "f.isra.0.part.0") && !renews(&checked, "f.isra")
            && !renews(&checked, "g.isra.0") && !renews(&checked, "f.cold"));
        let g = graph("0000000000001000 <f>:\n    1000:\tcall   1100 <f.isra.0>\n0000000000001100 <f.isra.0>:\n    1100:\tcall   1100 <f.isra.0>\n");
        let r = qualify_graph(&frames(&[("f", 32), ("f.isra", 48)]), &g, &names(&["f"]), "t").unwrap();
        assert_eq!(r.checked.iter().map(|c| (c.function.as_str(), c.frame)).collect::<Vec<_>>(), [("f", 32), ("f.isra.0", 48)]);
        assert_eq!(r.unchecked_path, 0);
    }

    #[test]
    fn unchecked_cycles_are_rejected() {
        let g = graph("\
0000000000001000 <f>:
    1000:\tcall   1100 <a.constprop.0>
0000000000001100 <a.constprop.0>:
    1100:\tcall   1200 <b>
0000000000001200 <b>:
    1200:\tjmp    1100 <a.constprop.0>
");
        let e = qualify_graph(&frames(&[("f", 32), ("a.constprop", 16), ("b", 16)]), &g, &names(&["f"]), "t").unwrap_err();
        assert_eq!(e.code, "E_CC_FAILED");
        assert_eq!(e.details["cycle"], json!(["a.constprop.0", "b", "a.constprop.0"]));
        let g = graph("0000000000001000 <f>:\n    1000:\tcall   1100 <u>\n0000000000001100 <u>:\n    1100:\tcall   1100 <u>\n");
        let e = qualify_graph(&frames(&[("f", 32), ("u", 16)]), &g, &names(&["f"]), "t").unwrap_err();
        assert_eq!(e.details["cycle"], json!(["u", "u"]));
    }

    #[test]
    fn unexpected_targets_are_rejected() {
        let cases = [
            ("    1000:\tcall   1234\n", "no target symbol"),
            ("    1000:\tcall   1104 <g+0x4>\n", "middle of g"),
            ("    1000:\tcall   2000 <data_object>\n", "not a function"),
            ("    1000:\tcall   1050 <puts@plt>\n", "allow-list"),
        ];
        for (insn, why) in cases {
            let g = graph(&format!("0000000000001000 <f>:\n{insn}0000000000001100 <g>:\n    1100:\tret\n\
                0000000000001050 <puts@plt>:\n    1050:\tjmp    *0x1(%rip)\n"));
            let e = qualify_graph(&frames(&[("f", 32), ("g", 16)]), &g, &names(&["f"]), "t").unwrap_err();
            assert_eq!(e.code, "E_CC_FAILED");
            assert!(format!("{e} {}", e.details).contains(why), "{why}: {e} {}", e.details);
        }
    }

    #[test]
    fn unreachable_toolchain_code_is_ignored_but_reachable_code_needs_a_frame() {
        let body = "0000000000001000 <frame_dummy>:\n    1000:\tjmp    *%rax\n    1002:\tcall   1234\n\
            0000000000001100 <f>:\n    1100:\tret\n";
        let relocs = "OFFSET           TYPE              VALUE\n\
            0000000000003df0 R_X86_64_RELATIVE  *ABS*+0x0000000000001000\n\
            0000000000003df8 R_X86_64_RELATIVE  *ABS*+0x0000000000001100\n";
        let g = CallGraph::from_objdump(&format!("{HEAD}{body}"), relocs);
        assert_eq!(g.address_taken, set(&["f", "frame_dummy"]));
        qualify_graph(&frames(&[("f", 32)]), &g, &names(&["f"]), "t").unwrap();
        let g = graph("0000000000001100 <f>:\n    1100:\tcall   1000 <frame_dummy>\n0000000000001000 <frame_dummy>:\n    1000:\tret\n");
        let e = qualify_graph(&frames(&[("f", 32)]), &g, &names(&["f"]), "t").unwrap_err();
        assert_eq!(e.details["function"], "frame_dummy");
    }

    #[test]
    fn address_taken_generated_functions_must_be_checked() {
        let relocs = "0000000000003df8 R_X86_64_RELATIVE  *ABS*+0x0000000000001200\n";
        let body = "0000000000001100 <f>:\n    1100:\tret\n0000000000001200 <drop>:\n    1200:\tret\n";
        let g = CallGraph::from_objdump(&format!("{HEAD}{body}"), relocs);
        let e = qualify_graph(&frames(&[("f", 32), ("drop", 16)]), &g, &names(&["f"]), "t").unwrap_err();
        assert_eq!(e.details["function"], "drop");
        qualify_graph(&frames(&[("f", 32), ("drop", 16)]), &g, &names(&["f", "drop"]), "t").unwrap();
    }

    #[test]
    fn clone_names_match_their_report_entry() {
        let g = graph("0000000000001000 <f>:\n    1000:\tcall   1100 <g.isra.0>\n0000000000001100 <g.isra.0>:\n    1100:\tret\n");
        let r = qualify_graph(&frames(&[("f", 32), ("g.isra", 40)]), &g, &names(&["f"]), "t").unwrap();
        assert_eq!(r.unchecked, [FrameBound { function: "g.isra.0".into(), frame: 40, bound: 56 }]);
        // GCC 16 reports `f.constprop.0.isra.0` as `f.constprop.isra` (tk-6b3944).
        let g = graph("0000000000001000 <f>:\n    1000:\tcall   1100 <f.constprop.0.isra.0>\n\
            0000000000001100 <f.constprop.0.isra.0>:\n    1100:\tcall   1200 <u.constprop.0.isra.0>\n\
            0000000000001200 <u.constprop.0.isra.0>:\n    1200:\tret\n");
        let fr = frames(&[("f", 32), ("f.constprop.isra", 48), ("u.constprop.isra", 24)]);
        let r = qualify_graph(&fr, &g, &names(&["f"]), "t").unwrap();
        assert_eq!(r.checked.iter().map(|c| (c.function.as_str(), c.frame)).collect::<Vec<_>>(),
            [("f", 32), ("f.constprop.0.isra.0", 48)]);
        assert_eq!(r.unchecked, [FrameBound { function: "u.constprop.0.isra.0".into(), frame: 24, bound: 40 }]);
    }

    #[test]
    fn a_frame_above_the_limit_is_rejected() {
        let g = graph("0000000000001000 <f>:\n    1000:\tret\n");
        let e = qualify_graph(&frames(&[("f", 262001)]), &g, &names(&["f"]), "t").unwrap_err();
        assert_eq!(e.details["bound"], 262001 + 8 + 8 + 128);
    }
}
