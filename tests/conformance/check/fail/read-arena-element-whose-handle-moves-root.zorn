//! expect: E_USE_AFTER_MOVE @ 19:12

struct Owner {
    data: Arena<i64>,
    values: [i64; 2],
}

fn index(move s: Owner) -> usize {
    return arena_len(in s.data);
}

fn handle(move s: Owner) -> Handle<i64> {
    let mut t = move s;
    return arena_alloc(inout t.data, 0);
}

fn check() -> i64 {
    let s = Owner { data: arena_new(), values: [0; 2] };
    return s.data[handle(move s)];
}

struct State {
    n: i64,
}

cell c {
    state: State;
    caps: [];
}

fn c.init() -> State {
    return State { n: 0 };
}

fn c.step(inout s: State, dt: f64) -> void {
    s.n = cast<i64>(dt);
}
