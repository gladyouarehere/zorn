//! expect: E_ALIAS_CONFLICT @ 17:34

struct Outer {
    part: State,
    data: Arena<i64>,
}

fn take(move s: Outer) -> i64 {
    return s.part.n;
}

fn add(in n: i64, delta: i64) -> i64 {
    return n + delta;
}

fn check(move s: Outer) -> i64 {
    return add(in s.part.n, take(move s));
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
