//! ticks: 1
//! expect-trap: TRAP_ASSERT in fail_first
//! expect-status: parked

fn fail_first() -> i32 {
    assert false;
    return 1;
}

fn fail_second() -> i32 {
    assert false;
    return 2;
}

struct State {
    value: i32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { value: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.value = fail_first() + fail_second();
}
