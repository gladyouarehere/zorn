//! ticks: 1
//! expect-trap: TRAP_INDEX_OOB in counter.step
//! expect-status: parked
//! expect-state: {"seen":8}

struct State {
    wide: [i32; 3],
    narrow: [i32; 2],
    seen: i32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { wide: [1, 2, 3], narrow: [1, 1], seen: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    for i in 0usize..3usize {
        s.seen += s.wide[i];
        s.seen += s.narrow[i];
    }
}
