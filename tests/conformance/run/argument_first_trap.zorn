//! ticks: 1
//! expect-trap: TRAP_ASSERT in first
//! expect-status: parked

fn first() -> i32 {
    assert false;
    return 1;
}

fn second() -> i32 {
    assert false;
    return 2;
}

fn select(a: i32, b: i32) -> i32 {
    return a + b;
}

struct State {
    result: i32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { result: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.result = select(first(), second());
}
