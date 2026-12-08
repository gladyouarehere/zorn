//! ticks: 1
//! step-deadline-ms: 50
//! expect-trap: TRAP_DEADLINE in counter.step
//! expect-status: parked
//! expect-state: {"entered":true}

struct State {
    entered: bool,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { entered: false };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.entered = true;
    while true {
        continue;
    }
}
