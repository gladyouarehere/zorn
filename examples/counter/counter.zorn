/// Persistent state of the counter cell: starts at 41 and adds `step_size` (1) per tick.
struct CounterState {
    count: i64,
    step_size: i64,
}

cell counter {
    state: CounterState;
    caps: [];
    invariant: state.step_size > 0;
}

fn counter.init() -> CounterState {
    return CounterState { count: 41, step_size: 1 };
}

fn counter.step(inout s: CounterState, dt: f64) -> void {
    s.count = s.count + s.step_size;
}
