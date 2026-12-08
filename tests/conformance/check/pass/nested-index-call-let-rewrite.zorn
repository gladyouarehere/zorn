//! expect: ok

fn get_index(inout a: [i64; 2]) -> usize {
    a[0] = 4;
    return 1;
}

fn clear(inout n: i64) -> void {
    n = 0;
}

fn check(inout a: [i64; 2]) -> void {
    let index = get_index(inout a);
    clear(inout a[index]);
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
