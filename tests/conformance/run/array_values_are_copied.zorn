//! ticks: 1
//! expect-state: {"source":[3,8],"changed":[3,13]}

fn updated(input: [i32; 2]) -> [i32; 2] {
    let mut local = input;
    local[1] += 4;
    return local;
}

struct State {
    source: [i32; 2],
    changed: [i32; 2],
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { source: [3, 8], changed: [0; 2] };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.changed = updated(s.source);
    s.changed[1] += 1;
}
