//! ticks: 1
//! expect-state: {"trace":12,"values":[10,99]}

fn pick(inout trace: i32) -> usize {
    trace = trace * 10 + 1;
    return 1;
}

fn produce(inout trace: i32) -> i32 {
    trace = trace * 10 + 2;
    return 99;
}

fn set(inout place: i32, value: i32) -> void {
    place = value;
}

struct State {
    trace: i32,
    values: [i32; 2],
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { trace: 0, values: [10, 20] };
}

fn counter.step(inout s: State, dt: f64) -> void {
    set(inout s.values[pick(inout s.trace)], produce(inout s.trace));
}
