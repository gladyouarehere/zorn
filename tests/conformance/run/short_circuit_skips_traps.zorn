//! ticks: 1
//! expect-state: {"and_skipped":false,"or_skipped":true,"and_taken":false,"or_taken":true,"calls":2}

fn bomb() -> bool {
    assert false;
    return true;
}

fn note(inout calls: i32, result: bool) -> bool {
    calls += 1;
    return result;
}

struct State {
    and_skipped: bool,
    or_skipped: bool,
    and_taken: bool,
    or_taken: bool,
    calls: i32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { and_skipped: true, or_skipped: false, and_taken: true, or_taken: false, calls: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.and_skipped = false && bomb();
    s.or_skipped = true || bomb();
    s.and_taken = true && note(inout s.calls, false);
    s.or_taken = false || note(inout s.calls, true);
}
