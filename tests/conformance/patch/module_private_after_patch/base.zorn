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

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { tally: text::Tally { words: 0 } };
}

fn counter.step(inout s: State, dt: f64) -> void {
    text::add(inout s.tally, 1);
}
