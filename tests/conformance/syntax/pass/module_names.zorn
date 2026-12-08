//! expect: ok
// Canonical form of composed libraries (DESIGN.md §10.6.6): qualified declarations, contextual
// `pub`, qualified types, literals, variants, patterns and calls, and a contextual `import`.
import text;

pub struct text::Tally {
    words: u64,
}

pub enum text::Kind {
    Word(u64),
    Blank,
}

pub fn text::count(inout t: text::Tally, k: text::Kind) -> void {
    match k {
        text::Kind::Word(n) => {
            t.words = text::helper(t.words, n);
        }
        text::Kind::Blank => {}
    }
}

fn text::helper(a: u64, b: u64) -> u64 {
    return a + b;
}

fn root(pub: u64, import: u64) -> text::Tally {
    let t = text::Tally { words: pub + import };
    let k = text::Kind::Blank;
    let w = text::Kind::Word(1);
    return t;
}
