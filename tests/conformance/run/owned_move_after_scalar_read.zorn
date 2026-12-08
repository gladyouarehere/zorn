//! ticks: 1
//! expect-state: {"observed":21,"remaining":2}

fn make() -> Arena<i32> {
    let mut a: Arena<i32> = arena_new();
    arena_alloc(inout a, 11);
    arena_alloc(inout a, 19);
    return move a;
}

fn consume(length: i32, move a: Arena<i32>) -> i32 {
    for h in handles(in a) {
        return length + a[h] + 8;
    }
    return 0;
}

struct State {
    observed: i32,
    remaining: usize,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { observed: 0, remaining: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    let arena = make();
    assert arena_len(in arena) == 2;
    s.observed = consume(cast<i32>(arena_len(in arena)), move arena);
    let local = make();
    s.remaining = arena_len(in local);
}
