//! expect: ok

struct Owner {
    data: Arena<i64>,
    values: [i64; 2],
}

fn index(move s: Owner) -> usize {
    return arena_len(in s.data);
}

fn check() -> i64 {
    let mut s = Owner { data: arena_new(), values: [0; 2] };
    let t = Owner { data: arena_new(), values: [0; 2] };
    s.values[index(move t)] = 1;
    return s.values[index(t2())];
}

fn t2() -> Owner {
    return Owner { data: arena_new(), values: [0; 2] };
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
