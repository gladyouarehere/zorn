//! expect: E_CAST_INVALID @ 6:12

enum ParseResult { Ok(i64), Err(usize) }

fn code(a: ParseResult) -> u32 {
    return cast<u32>(a);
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
