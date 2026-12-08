//! expect: E_ALIAS_CONFLICT @ 17:33

fn bump(inout s: State) -> i64 {
    s.n += 1;
    return s.n;
}

fn add(in n: i64, delta: i64) -> i64 {
    return n + delta;
}

fn sum(in first: i64, in second: i64) -> i64 {
    return first + second;
}

fn check(inout s: State) -> i64 {
    return sum(in s.n, in (bump(inout s) + 1));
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
