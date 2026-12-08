//! expect: ok

struct Owner {
    data: Arena<i64>,
    values: [i64; 2],
}

fn index(move s: Owner) -> usize {
    return arena_len(in s.data);
}

fn check() -> i64 {
    let s = Owner { data: arena_new(), values: [0; 2] };
    let first = s.values[arena_len(in s.data)];
    return first + cast<i64>(index(move s));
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
