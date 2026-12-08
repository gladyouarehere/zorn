//! ticks: 1
//! expect-state: {"trace":123,"values":[[10,20],[99,40]]}

fn produce(inout trace: i32) -> i32 {
    trace = trace * 10 + 1;
    return 99;
}

fn mark(inout trace: i32, digit: i32, index: usize) -> usize {
    trace = trace * 10 + digit;
    return index;
}

struct State {
    trace: i32,
    values: [[i32; 2]; 2],
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { trace: 0, values: [[10, 20], [30, 40]] };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.values[mark(inout s.trace, 2, 1)][mark(inout s.trace, 3, 0)] = produce(inout s.trace);
}
