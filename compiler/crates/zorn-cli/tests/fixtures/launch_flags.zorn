struct State {
    steps: u64,
    second_dt: f64,
    max_dt: f64,
    values: Arena<u64>,
}

cell flags {
    state: State;
    caps: [];
}

fn flags.init() -> State {
    return State { steps: 0, second_dt: 0.0, max_dt: 0.0, values: arena_new() };
}

fn flags.step(inout s: State, dt: f64) -> void {
    if s.steps == 0 {
        let _handle = arena_alloc(inout s.values, 7u64);
    }
    if s.steps == 1 {
        s.second_dt = dt;
    }
    if dt > s.max_dt {
        s.max_dt = dt;
    }
    s.steps = s.steps + 1;
}
