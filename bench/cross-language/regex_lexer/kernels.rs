// Thompson NFA simulation, lazily built DFA, and source lexer in Rust (README.md).
use std::slice;

const OP_MATCH: u8 = 0;
const OP_RANGE: u8 = 1;
const OP_SPLIT: u8 = 2;
const OP_JMP: u8 = 3;
const DFA_LIMIT: u32 = 10000;
const TABLE_SIZE: u32 = 2 * DFA_LIMIT;

struct Nfa {
    n: u32,
    start: u32,
    op: Vec<u8>,
    lo: Vec<u8>,
    hi: Vec<u8>,
    x: Vec<u32>,
    y: Vec<u32>,
    mark: Vec<u32>, // visited marks of the current closure
    gen_: u32,
    stack: Vec<u32>,
}

impl Nfa {
    fn load(p: &[u8]) -> Option<Nfa> {
        if p.len() < 8 || &p[..4] != b"ZRX1" {
            return None;
        }
        let n = p[4] as u32 | (p[5] as u32) << 8;
        let start = p[6] as u32 | (p[7] as u32) << 8;
        if n == 0 || start >= n || p.len() != 8 + n as usize * 8 {
            return None;
        }
        let size = n as usize;
        let mut m = Nfa {
            n,
            start,
            op: vec![0; size],
            lo: vec![0; size],
            hi: vec![0; size],
            x: vec![0; size],
            y: vec![0; size],
            mark: vec![0; size],
            gen_: 0,
            stack: vec![0; size],
        };
        for (i, q) in p[8..].chunks_exact(8).enumerate() {
            m.op[i] = q[0];
            m.lo[i] = q[1];
            m.hi[i] = q[2];
            m.x[i] = q[4] as u32 | (q[5] as u32) << 8;
            m.y[i] = q[6] as u32 | (q[7] as u32) << 8;
            if m.op[i] > OP_JMP || m.x[i] >= n || m.y[i] >= n {
                return None;
            }
        }
        Some(m)
    }

    fn next_gen(&mut self) {
        self.gen_ = self.gen_.wrapping_add(1);
        if self.gen_ == 0 {
            self.mark.fill(0);
            self.gen_ = 1;
        }
    }

    /// Add the closure of s to list (RANGE and MATCH states only); returns the new length.
    fn add(&mut self, mut s: u32, list: &mut [u32], mut len: usize) -> usize {
        // Marking on push keeps every state on the stack at most once.
        let g = self.gen_;
        if self.mark[s as usize] == g {
            return len;
        }
        self.mark[s as usize] = g;
        let mut top = 0;
        self.stack[top] = s;
        top += 1;
        while top > 0 {
            top -= 1;
            s = self.stack[top];
            let mut succ = [0u32; 2];
            let mut count = 0;
            match self.op[s as usize] {
                OP_SPLIT => {
                    succ = [self.x[s as usize], self.y[s as usize]];
                    count = 2;
                }
                OP_JMP => {
                    succ[0] = self.x[s as usize];
                    count = 1;
                }
                _ => {
                    list[len] = s;
                    len += 1;
                }
            }
            for &t in &succ[..count] {
                if self.mark[t as usize] != g {
                    self.mark[t as usize] = g;
                    self.stack[top] = t;
                    top += 1;
                }
            }
        }
        len
    }
}

/// Returns the position after the next '\n', or the end of input.
fn skip_line(input: &[u8], pos: usize) -> usize {
    match input[pos..].iter().position(|&b| b == b'\n') {
        Some(i) => pos + i + 1,
        None => input.len(),
    }
}

/// Turns a C pointer and length into a slice; a null pointer is only valid with length 0.
fn bytes<'a>(p: *const u8, len: usize) -> &'a [u8] {
    if len == 0 { &[] } else { unsafe { slice::from_raw_parts(p, len) } }
}

fn outputs<'a>(out: *mut u64, len: usize) -> &'a mut [u64] {
    unsafe { slice::from_raw_parts_mut(out, len) }
}

#[unsafe(no_mangle)]
pub extern "C" fn rx_nfa(prog: *const u8, prog_len: usize, input: *const u8, n: usize, out: *mut u64) -> i32 {
    let Some(mut m) = Nfa::load(bytes(prog, prog_len)) else { return -1 };
    let input = bytes(input, n);
    let mut cur = vec![0u32; m.n as usize];
    let mut nxt = vec![0u32; m.n as usize];
    let (mut lines, mut matched, mut linesum, mut steps) = (0u64, 0u64, 0u64, 0u64);
    let mut pos = 0;
    while pos < n {
        lines += 1;
        m.next_gen();
        let start = m.start;
        let mut len = m.add(start, &mut cur, 0);
        let mut accept = cur[..len].iter().any(|&s| m.op[s as usize] == OP_MATCH);
        while pos < n && input[pos] != b'\n' && !accept {
            let c = input[pos];
            pos += 1;
            m.next_gen();
            let mut next_len = 0;
            for &s in &cur[..len] {
                let i = s as usize;
                if m.op[i] != OP_RANGE {
                    continue;
                }
                steps += 1;
                if m.lo[i] <= c && c <= m.hi[i] {
                    next_len = m.add(m.x[i], &mut nxt, next_len);
                }
            }
            next_len = m.add(start, &mut nxt, next_len);
            accept = nxt[..next_len].iter().any(|&s| m.op[s as usize] == OP_MATCH);
            std::mem::swap(&mut cur, &mut nxt);
            len = next_len;
        }
        if accept {
            matched += 1;
            linesum += lines;
        }
        pos = if pos < n { skip_line(input, pos) } else { n };
    }
    outputs(out, 4).copy_from_slice(&[lines, matched, linesum, steps]);
    0
}

struct Dfa {
    trans: Vec<i32>,    // states * 256, -1 = not built yet
    offset: Vec<u32>,   // states + 1 offsets into members
    members: Vec<u32>,
    accept: Vec<bool>,
    table: Vec<i32>,    // open addressing, 2 * DFA_LIMIT slots
}

impl Dfa {
    fn count(&self) -> u32 {
        self.accept.len() as u32
    }

    /// Intern the sorted set; returns its state id or None at the limit.
    fn intern(&mut self, m: &Nfa, set: &mut [u32]) -> Option<usize> {
        set.sort_unstable();
        let mut h: u32 = 2166136261;
        for &s in set.iter() {
            h = (h ^ s).wrapping_mul(16777619);
        }
        let mut slot = h % TABLE_SIZE;
        loop {
            let id = self.table[slot as usize];
            if id < 0 {
                if self.count() == DFA_LIMIT {
                    return None;
                }
                let id = self.accept.len();
                self.table[slot as usize] = id as i32;
                self.members.extend_from_slice(set);
                self.offset.push(self.members.len() as u32);
                self.accept.push(set.iter().any(|&s| m.op[s as usize] == OP_MATCH));
                self.trans.resize(self.trans.len() + 256, -1);
                return Some(id);
            }
            let id = id as usize;
            let (a, b) = (self.offset[id] as usize, self.offset[id + 1] as usize);
            if self.members[a..b] == *set {
                return Some(id);
            }
            slot = (slot + 1) % TABLE_SIZE;
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn rx_dfa(prog: *const u8, prog_len: usize, input: *const u8, n: usize, out: *mut u64) -> i32 {
    let Some(mut m) = Nfa::load(bytes(prog, prog_len)) else { return -1 };
    let input = bytes(input, n);
    let mut set = vec![0u32; m.n as usize];
    let mut d = Dfa { trans: Vec::new(), offset: vec![0], members: Vec::new(), accept: Vec::new(),
                      table: vec![-1; TABLE_SIZE as usize] };
    m.next_gen();
    let start = m.start;
    let len = m.add(start, &mut set, 0);
    let Some(initial) = d.intern(&m, &mut set[..len]) else { return -1 };
    let (mut lines, mut matched, mut linesum) = (0u64, 0u64, 0u64);
    let mut pos = 0;
    while pos < n {
        lines += 1;
        let mut s = initial;
        while pos < n && input[pos] != b'\n' && !d.accept[s] {
            let c = input[pos];
            pos += 1;
            let mut t = d.trans[s * 256 + c as usize];
            if t < 0 {
                m.next_gen();
                let mut len = 0;
                for i in d.offset[s] as usize..d.offset[s + 1] as usize {
                    let q = d.members[i] as usize;
                    if m.op[q] == OP_RANGE && m.lo[q] <= c && c <= m.hi[q] {
                        len = m.add(m.x[q], &mut set, len);
                    }
                }
                len = m.add(start, &mut set, len);
                let Some(id) = d.intern(&m, &mut set[..len]) else { return -1 };
                t = id as i32;
                d.trans[s * 256 + c as usize] = t;
            }
            s = t as usize;
        }
        if d.accept[s] {
            matched += 1;
            linesum += lines;
        }
        pos = if pos < n { skip_line(input, pos) } else { n };
    }
    outputs(out, 4).copy_from_slice(&[lines, matched, linesum, d.count() as u64]);
    0
}

// --- Lexer -------------------------------------------------------------------

const K_IDENT: usize = 1;
const K_KEYWORD: usize = 2;
const K_INT: usize = 3;
const K_FLOAT: usize = 4;
const K_STRING: usize = 5;
const K_PUNCT: usize = 6;
const K_COMMENT: usize = 7;
// Byte classes: 1 identifier start, 2 digit, 4 whitespace, 8 single-byte punctuation.
const C_ALPHA: u8 = 1;
const C_DIGIT: u8 = 2;
const C_SPACE: u8 = 4;
const C_PUNCT: u8 = 8;

fn classes() -> [u8; 256] {
    let mut t = [0u8; 256];
    for c in b'A'..=b'Z' {
        t[c as usize] = C_ALPHA;
        t[c as usize + 32] = C_ALPHA;
    }
    t[b'_' as usize] = C_ALPHA;
    for c in b'0'..=b'9' {
        t[c as usize] = C_DIGIT;
    }
    for &c in b" \t\r\n" {
        t[c as usize] = C_SPACE;
    }
    for &c in b"{}()[],;:.+-*/%<>=!&|^~?@#" {
        t[c as usize] = C_PUNCT;
    }
    t
}

/// Keywords packed little-endian into an integer (all are at most 6 bytes).
fn keyword(s: &[u8]) -> bool {
    if s.len() > 6 {
        return false;
    }
    let w = s.iter().rev().fold(0u64, |w, &b| w * 256 + b as u64);
    matches!(w, 28262 | 7628140 | 7632237 | 26217 | 1702063205 | 435610544247 | 7499622 | 28265
        | 121437875889522 | 127970521019507 | 1819043171 | 1702195828 | 435728179558 | 1819047278
        | 448345170285 | 500186443369)
}

/// Two-byte operators as first + 256 * second.
fn punct2(pair: u32) -> bool {
    matches!(pair, 15917 | 15677 | 15649 | 15676 | 15678 | 9766 | 31868 | 11822 | 15659 | 15661 | 15658
        | 15663 | 14906 | 15933)
}

#[unsafe(no_mangle)]
pub extern "C" fn lex(input: *const u8, n: usize, out: *mut u64) -> i32 {
    let input = bytes(input, n);
    let out = outputs(out, 9);
    let t = classes();
    let mut h: u32 = 2166136261;
    let mut tokens = 0u64;
    let mut counts = [0u64; 8];
    let mut pos = 0;
    while pos < n {
        let c = input[pos];
        let cls = t[c as usize];
        let start = pos;
        let kind;
        if cls == C_SPACE {
            pos += 1;
            continue;
        }
        if c == b'/' && pos + 1 < n && input[pos + 1] == b'/' {
            while pos < n && input[pos] != b'\n' {
                pos += 1;
            }
            kind = K_COMMENT;
        } else if cls == C_ALPHA {
            pos += 1;
            while pos < n && t[input[pos] as usize] & (C_ALPHA | C_DIGIT) != 0 {
                pos += 1;
            }
            kind = if keyword(&input[start..pos]) { K_KEYWORD } else { K_IDENT };
        } else if cls == C_DIGIT {
            let mut k = K_INT;
            while pos < n && t[input[pos] as usize] == C_DIGIT {
                pos += 1;
            }
            if pos + 1 < n && input[pos] == b'.' && t[input[pos + 1] as usize] == C_DIGIT {
                pos += 2;
                while pos < n && t[input[pos] as usize] == C_DIGIT {
                    pos += 1;
                }
                k = K_FLOAT;
            }
            if pos < n && input[pos] | 32 == b'e' {
                let mut q = pos + 1;
                if q < n && (input[q] == b'+' || input[q] == b'-') {
                    q += 1;
                }
                if q < n && t[input[q] as usize] == C_DIGIT {
                    pos = q;
                    while pos < n && t[input[pos] as usize] == C_DIGIT {
                        pos += 1;
                    }
                    k = K_FLOAT;
                }
            }
            while pos < n && t[input[pos] as usize] & (C_ALPHA | C_DIGIT) != 0 {
                pos += 1;
            }
            kind = k;
        } else if c == b'"' {
            pos += 1;
            loop {
                if pos >= n || input[pos] == b'\n' {
                    out[0] = start as u64;
                    return 1;
                }
                let d = input[pos];
                pos += 1;
                if d == b'"' {
                    break;
                }
                if d == b'\\' {
                    if pos >= n || input[pos] == b'\n' {
                        out[0] = start as u64;
                        return 1;
                    }
                    pos += 1;
                }
            }
            kind = K_STRING;
        } else {
            if pos + 1 < n && punct2(c as u32 + 256 * input[pos + 1] as u32) {
                pos += 2;
            } else if cls == C_PUNCT {
                pos += 1;
            } else {
                out[0] = start as u64;
                return 1;
            }
            kind = K_PUNCT;
        }
        tokens += 1;
        counts[kind] += 1;
        h = (h ^ kind as u32).wrapping_mul(16777619);
        h = (h ^ start as u32).wrapping_mul(16777619);
        h = (h ^ (pos - start) as u32).wrapping_mul(16777619);
    }
    out[0] = tokens;
    out[1] = h as u64;
    out[2..9].copy_from_slice(&counts[1..8]);
    0
}
