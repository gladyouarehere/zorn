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
    s.count += increment();
}

fn increment() -> i64 {
    return 1;
}
