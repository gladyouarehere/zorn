//! expect: E_USE_AFTER_MOVE @ 13:25

struct Holder {
    n: i64,
    data: Arena<i64>,
}

fn take(move s: Holder, n: i64) -> i64 {
    return n + cast<i64>(arena_len(in s.data));
}

fn check(move s: Holder) -> i64 {
    return take(move s, s.n);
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
