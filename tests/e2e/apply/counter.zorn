enum Phase {
    Waiting,
    Running,
}

struct Meter {
    reading: i64,
    valid: bool,
}

struct Tag {
    code: i64,
    rank: u32,
}

struct CounterState {
    count: i64,
    step_size: i64,
    phase: Phase,
    meter: Meter,
    tag: Tag,
}

cell counter {
    state: CounterState;
    caps: [];
    invariant: state.step_size > 0;
}

fn counter.init() -> CounterState {
    return CounterState { count: 0, step_size: 1, phase: Phase::Running,
        meter: Meter { reading: 41, valid: true }, tag: Tag { code: 23, rank: 7 } };
}

fn counter.step(inout s: CounterState, dt: f64) -> void {
    s.count = s.count + s.step_size;
}

fn legacy() -> i64 {
    return 17;
}
