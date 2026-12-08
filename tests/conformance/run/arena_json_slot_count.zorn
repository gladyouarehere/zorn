//! expect-state: {"values":{"len":1,"slots":2,"items":[{"handle":{"index":0,"gen":1},"value":12}]}}
//! ticks: 1

struct State {
    values: Arena<i64>,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { values: arena_new() };
}

fn counter.step(inout s: State, dt: f64) -> void {
    arena_alloc(inout s.values, 12);
    let last = arena_alloc(inout s.values, 34);
    assert arena_free(inout s.values, last);
}
