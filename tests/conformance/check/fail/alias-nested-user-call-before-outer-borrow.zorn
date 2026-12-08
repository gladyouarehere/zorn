//! expect: E_ALIAS_CONFLICT @ 13:25

fn bump(inout s: State) -> i64 {
    s.n += 1;
    return s.n;
}

fn reverse(delta: i64, in n: i64) -> i64 {
    return n + delta;
}

fn check(inout s: State) -> i64 {
    return reverse(bump(inout s), in s.n);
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
