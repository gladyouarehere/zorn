//! ticks: 2
//! expect-state: {"seen": 8}

struct State {
    seen: u32,
}

cell counter {
    state: State;
    caps: [];
}

fn unused(parameter: u32) -> u32 {
    return 0;
}

fn counter.init() -> State {
    return State { seen: 2 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    let unused_local = 21;
    let mut x = s.seen;
    x = x;
    if true {
    } else {
        x = 33;
    }
    if false {
        x = 44;
    }
    if x >= 0 && x == x {
        s.seen = x + 3;
    }
}
