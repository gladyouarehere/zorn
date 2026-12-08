//! expect: E_MUTATE_IN @ 8:5

struct Nested {
    part: State,
}

fn bump(in s: Nested) -> void {
    s.part.n += 1;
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
