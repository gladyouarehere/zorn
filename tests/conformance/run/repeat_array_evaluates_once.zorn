//! ticks: 1
//! expect-state: {"values":[1,1,1,1],"calls":1}

fn next(inout calls: i32) -> i32 {
    calls += 1;
    return calls;
}

struct State {
    values: [i32; 4],
    calls: i32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { values: [0; 4], calls: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.values = [next(inout s.calls); 4];
}
