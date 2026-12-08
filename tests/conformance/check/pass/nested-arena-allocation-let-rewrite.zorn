//! expect: ok

fn choose(inout value: i64, h: Handle<i64>) -> Handle<i64> {
    value = 0;
    return h;
}

fn check(inout a: Arena<i64>, h: Handle<i64>) -> Handle<i64> {
    let allocated = arena_alloc(inout a, 7);
    return choose(inout a[h], allocated);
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
