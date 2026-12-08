//! ticks: 1
//! expect-trap: TRAP_STALE_HANDLE in counter.step
//! expect-status: parked
//! expect-state: {"seen":27}

struct State {
    values: Arena<i32>,
    seen: i32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { values: arena_new(), seen: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    let first = arena_alloc(inout s.values, 5);
    let second = arena_alloc(inout s.values, 12);
    let mut h = first;
    s.seen = s.values[h];
    for i in 0usize..2usize {
        s.seen += s.values[h];
        h = second;
    }
    for live in handles(in s.values) {
        s.seen += s.values[live];
        assert arena_free(inout s.values, live);
        s.seen = s.values[live];
    }
}
