//! expect: E_MUTATE_IN @ 8:10

fn bump(inout x: i64) -> void {
    x += 1;
}

fn check(in a: Arena<State>, h: Handle<State>) -> void {
    bump(inout a[h].n);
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
