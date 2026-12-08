//! ticks: 1
//! step-deadline-ms: 50
//! expect-trap: TRAP_DEADLINE in branch
//! expect-status: parked
//! expect-state: {"result":0}

fn branch(n: u32) -> u64 {
    if n == 0 {
        return 1;
    }
    return branch(n - 1) + branch(n - 1);
}

struct State {
    depth: u32,
    result: u64,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { depth: 48, result: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.result = branch(s.depth);
}
