//! A deterministic pseudo-random generator and a byte-level mutation engine.
//!
//! Everything here is a pure function of the seed, so a run with the same `--seed` and the same
//! corpus produces the same inputs in the same order.

/// splitmix64: small, fast and good enough to drive mutations.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self { Self(seed) }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A value in `0..n`; `n == 0` yields 0.
    pub fn below(&mut self, n: usize) -> usize {
        if n == 0 { 0 } else { (self.next_u64() % n as u64) as usize }
    }

    /// A value in `lo..=hi`.
    pub fn range(&mut self, lo: usize, hi: usize) -> usize { lo + self.below(hi - lo + 1) }

    pub fn chance(&mut self, one_in: usize) -> bool { self.below(one_in) == 0 }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T { &items[self.below(items.len())] }
}

/// FNV-1a, used to name artifacts and to derive per-input seeds.
pub fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Keywords of the lexer (`zorn-syntax/src/lexer.rs`, `word` and `primitive`), the contextual words
/// of the grammar, and its punctuation.
const WORDS: &[&str] = &[
    "struct", "enum", "cell", "fn", "extern", "patch", "migrate", "in", "inout", "move", "let", "mut",
    "if", "else", "while", "for", "match", "return", "break", "continue", "assert", "true", "false",
    "cast", "truncate", "Some", "None", "void", "update_point", "Arena", "Seq", "Bytes", "String",
    "Handle", "Option", "str", "_", "bool", "i8", "i16", "i32", "i64", "isize", "u8", "u16", "u32",
    "u64", "usize", "f32", "f64",
    // Contextual words.
    "state", "caps", "invariant", "invariants", "base", "old", "dispatch", "pub", "import", "remove",
    "clear", "init", "step", "destroy", "handles", "main", "exit", "arg", "log", "print", "println",
    "alloc", "free", "get", "len", "push", "\"C\"", "self", "target", "State", "Queue", "Mode",
];

const PUNCT: &[&str] = &[
    "(", ")", "[", "]", "{", "}", ",", ":", ";", ".", "..", "::", "->", "=>", "+", "-", "*", "/", "%",
    "&", "|", "^", "!", "~", "<<", ">>", "&&", "||", "=", "==", "!=", "<", "<=", ">", ">=", "+=",
    "-=", "*=", "/=", "%=", "&=", "|=", "^=", "<<=", ">>=", "++", "&mut ", "@", "$", "`", "?",
];

/// Snippets aimed at the lexer's and parser's edges.
const SNIPPETS: &[&str] = &[
    "//", "///", "// é\n", "/*", "*/", "/* x */", "\"", "\"\\u{10FFFF}\"", "\"\\u{D800}\"", "\"\\q\"",
    "\"\\x\"", "\\", "\n", "\r\n", "\r", "\t", "\0", "\u{feff}", "é", "𝔘𝔫𝔦", "ı", "\u{200d}",
    "#{{ir_hash}}", "#{{type_hash:State}}", "#{{type_hash:", "}}", "#deadbeef", "#DEADBEEF", "#1234567",
    "#0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0",
    "0", "1", "-1", "0x", "0b2", "0o8", "1_", "1__0", "1e", "1e999", "1.5e-400", "0.1f32", "255u8",
    "256u8", "-129i8", "18446744073709551615u64", "18446744073709551616", "-9223372036854775808i64",
    "340282366920938463463374607431768211456", "99999999999999999999999999999999999999999999999999",
    "fn f() -> void {}", "struct S { a: i64 }", "enum E { A, B(i64) }", "cell c { state: S; caps: []; }",
    "let x = 1;", "return 0;", "match x { _ => {} }", "f(in x, inout y, move z)", "x[0].y",
    "patch c base #12345678 {}", "migrate S#12345678 -> S (old) { return S { ..old }; }",
];

fn nested(open: &str, close: &str, depth: usize) -> String {
    format!("{}1{}", open.repeat(depth), close.repeat(depth))
}

/// The dictionary of whole tokens and snippets that mutations insert.
pub fn dictionary() -> Vec<String> {
    let mut entries: Vec<String> = WORDS.iter().chain(PUNCT).chain(SNIPPETS).map(|s| (*s).to_string()).collect();
    for depth in [127, 128, 129, 300] {
        entries.push(nested("(", ")", depth));
        entries.push(nested("[", "]", depth));
        entries.push(nested("f(", ")", depth));
        entries.push(format!("{}1", "~".repeat(depth)));
        entries.push(format!("{}i64{}", "Option<".repeat(depth), ">".repeat(depth)));
        entries.push(format!("{}{}", "if true {".repeat(depth), "}".repeat(depth)));
        entries.push(format!("{}{}", "{".repeat(depth), "}".repeat(depth)));
    }
    entries.push("(".repeat(4096));
    entries.push("9".repeat(4096));
    entries.push("x".repeat(300));
    entries
}

const INTERESTING: &[u8] = b"\0\xff\n\r\t \"'{}()[];:,./\\#0_-+<>=!&|~e\x7f\xc3\xa9\xf0\x80";

/// Mutates byte inputs. `max_len` bounds the size of every produced input.
pub struct Mutator {
    pub dictionary: Vec<String>,
    pub max_len: usize,
}

impl Default for Mutator {
    fn default() -> Self { Self { dictionary: dictionary(), max_len: 64 * 1024 } }
}

impl Mutator {
    /// Applies one to eight stacked mutations (half the time exactly one) to a copy of `input`. `others` supplies splice donors.
    pub fn mutate(&self, rng: &mut Rng, input: &[u8], others: &[Vec<u8>]) -> Vec<u8> {
        let mut data = input.to_vec();
        let rounds = if rng.chance(2) { 1 } else { 1 << rng.below(4) };
        for _ in 0..rounds {
            self.mutate_once(rng, &mut data, others);
            if data.len() > self.max_len { data.truncate(self.max_len); }
        }
        data
    }

    fn mutate_once(&self, rng: &mut Rng, data: &mut Vec<u8>, others: &[Vec<u8>]) {
        let len = data.len();
        match rng.below(14) {
            // Bit flip.
            0 if len > 0 => { let i = rng.below(len); data[i] ^= 1 << rng.below(8); }
            // Byte set.
            1 if len > 0 => {
                let i = rng.below(len);
                data[i] = if rng.chance(2) { *rng.pick(INTERESTING) } else { rng.next_u64() as u8 };
            }
            // Byte insert.
            2 => {
                let byte = if rng.chance(2) { *rng.pick(INTERESTING) } else { rng.next_u64() as u8 };
                data.insert(rng.below(len + 1), byte);
            }
            // Byte delete.
            3 if len > 0 => { data.remove(rng.below(len)); }
            // Chunk duplicate.
            4 if len > 0 => {
                let (start, end) = chunk(rng, len);
                let piece = data[start..end].to_vec();
                let at = rng.below(len + 1);
                data.splice(at..at, piece);
            }
            // Chunk delete.
            5 if len > 0 => { let (start, end) = chunk(rng, len); data.drain(start..end); }
            // Chunk swap.
            6 if len > 1 => {
                let (a0, a1) = chunk(rng, len);
                let (b0, b1) = chunk(rng, len);
                let ((a0, a1), (b0, b1)) = if a0 <= b0 { ((a0, a1), (b0, b1)) } else { ((b0, b1), (a0, a1)) };
                if a1 <= b0 {
                    let mut out = data[..a0].to_vec();
                    out.extend_from_slice(&data[b0..b1]);
                    out.extend_from_slice(&data[a1..b0]);
                    out.extend_from_slice(&data[a0..a1]);
                    out.extend_from_slice(&data[b1..]);
                    *data = out;
                }
            }
            // Truncate.
            7 if len > 0 => data.truncate(rng.below(len)),
            // Splice from another corpus entry.
            8 if !others.is_empty() => {
                let donor = rng.pick(others);
                if donor.is_empty() { return; }
                if rng.chance(2) {
                    let cut = rng.below(len + 1);
                    let from = rng.below(donor.len());
                    data.truncate(cut);
                    data.extend_from_slice(&donor[from..]);
                } else {
                    let (start, end) = chunk(rng, donor.len());
                    let at = rng.below(len + 1);
                    data.splice(at..at, donor[start..end].iter().copied());
                }
            }
            // Insert whitespace or a comment between two tokens: spans must follow the source,
            // not an assumed spelling.
            10 if len > 0 => {
                let at = boundary(rng, data);
                let trivia: &[&str] = &[" ", "  ", "\n", "\n\n", "\t", "\r\n", "// c\n", "/// d\n", " // é\n"];
                data.splice(at..at, rng.pick(trivia).bytes());
            }
            // Insert a dictionary entry, preferably at a token boundary.
            9 | 10 => {
                let word = rng.pick(&self.dictionary).as_bytes().to_vec();
                let at = boundary(rng, data);
                let mut piece = word;
                if rng.chance(2) { piece.push(b' '); }
                data.splice(at..at, piece);
            }
            // Overwrite a word with a dictionary entry.
            11 if len > 0 => {
                let at = rng.below(len);
                let start = (0..=at).rev().find(|&i| i == 0 || !is_word(data[i - 1])).unwrap_or(0);
                let end = (at..len).find(|&i| !is_word(data[i])).unwrap_or(len);
                let word = rng.pick(&self.dictionary).as_bytes().to_vec();
                data.splice(start..end.max(start), word);
            }
            // Replace a number with an extreme one.
            12 => {
                let digits: Vec<usize> = (0..len).filter(|&i| data[i].is_ascii_digit()).collect();
                if digits.is_empty() { return; }
                let at = *rng.pick(&digits);
                let start = (0..=at).rev().find(|&i| i == 0 || !data[i - 1].is_ascii_alphanumeric()).unwrap_or(0);
                let end = (at..len).find(|&i| !data[i].is_ascii_alphanumeric() && data[i] != b'_').unwrap_or(len);
                let replacement: &[&str] = &["0", "1", "255", "256", "65536", "2147483648", "4294967296",
                    "9223372036854775807", "9223372036854775808", "18446744073709551616", "0x0", "0xffffffffffffffff",
                    "1e308", "1e309", "0.0", "-0"];
                data.splice(start..end, rng.pick(replacement).bytes());
            }
            // Repeat a short slice many times (deep nesting from an existing opener).
            _ if len > 0 => {
                let i = rng.below(len);
                let piece_len = rng.range(1, 4.min(len - i));
                let piece = data[i..i + piece_len].to_vec();
                let times = *rng.pick(&[2usize, 16, 127, 128, 129, 200]);
                let repeated: Vec<u8> = piece.iter().copied().cycle().take(piece_len * times).collect();
                data.splice(i..i, repeated);
            }
            _ => {
                let word = rng.pick(&self.dictionary).as_bytes().to_vec();
                data.extend_from_slice(&word);
            }
        }
    }
}

fn is_word(b: u8) -> bool { b.is_ascii_alphanumeric() || b == b'_' }

fn chunk(rng: &mut Rng, len: usize) -> (usize, usize) {
    let start = rng.below(len);
    let max = (len - start).min(if rng.chance(4) { len } else { 64 });
    (start, start + rng.range(1, max.max(1)))
}

fn boundary(rng: &mut Rng, data: &[u8]) -> usize {
    let len = data.len();
    let at = rng.below(len + 1);
    if rng.chance(4) { return at; }
    (at..len).find(|&i| !is_word(data[i])).unwrap_or(len)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutations_are_deterministic_and_bounded() {
        let mutator = Mutator { max_len: 256, ..Mutator::default() };
        let others = vec![b"struct S { a: i64 }".to_vec(), Vec::new()];
        let run = |seed| {
            let mut rng = Rng::new(seed);
            let mut input = b"fn f() -> i64 { return 1; }".to_vec();
            for _ in 0..2000 {
                input = mutator.mutate(&mut rng, &input, &others);
                assert!(input.len() <= 256);
            }
            input
        };
        assert_eq!(run(7), run(7));
        assert_ne!(run(7), run(8));
    }
}
