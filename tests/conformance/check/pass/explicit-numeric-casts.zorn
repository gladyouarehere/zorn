//! expect: ok

enum Mode { Ready }

fn convert(x: u32, enabled: bool) -> u8 {
    let mode = cast<Mode>(x);
    let bits = cast<u32>(mode) + cast<u32>(enabled);
    return truncate<u8>(bits);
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
