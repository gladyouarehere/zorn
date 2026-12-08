//! expect: E_ALIAS_CONFLICT @ 12:32

struct Outer {
    contents: Arena<State>,
}

fn set(inout value: i64, in a: Arena<State>) -> void {
    value = cast<i64>(arena_len(in a));
}

fn check(inout s: Outer, h: Handle<State>) -> void {
    set(inout s.contents[h].n, in s.contents);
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
