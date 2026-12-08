struct Detached {
    value: i64,
}

struct CounterState {
    count: i64,
}

cell counter {
    state: CounterState;
    caps: [];
}

fn counter.init() -> CounterState {
    return CounterState { count: 2 };
}

fn counter.step(inout s: CounterState, dt: f64) -> void {
    s.count += 1;
}
