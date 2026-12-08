//! expect: ok

fn inspect(in s: State) -> i64 {
    return s.n;
}

fn write(inout n: i64, value: i64) -> void {
    n = value;
}

fn check(inout s: State) -> void {
    write(inout s.n, inspect(in s));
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
