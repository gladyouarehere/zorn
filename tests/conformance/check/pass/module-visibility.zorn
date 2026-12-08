//! expect: ok
// A single-file program in the canonical form of a composed library (DESIGN.md §10.6.6): the
// root uses public module declarations; the module uses its own private helper.

pub struct text::Tally {
    words: u64,
}

pub fn text::add(inout t: text::Tally, spaces: u64) -> void {
    t.words = t.words + text::helper(spaces);
}

fn text::helper(spaces: u64) -> u64 {
    return spaces + 1;
}

struct State {
    tally: text::Tally,
}

cell c {
    state: State;
    caps: [];
}

fn c.init() -> State {
    return State { tally: text::Tally { words: 0 } };
}

fn c.step(inout s: State, dt: f64) -> void {
    text::add(inout s.tally, cast<u64>(dt));
}
