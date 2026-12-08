//! ticks: 1
//! expect-state: {"present":12,"absent":9,"arg_calls":2}

fn fallback(inout calls: i32) -> i32 {
    calls += 1;
    return 9;
}

struct State {
    value: Option<i32>,
    missing: Option<i32>,
    present: i32,
    absent: i32,
    arg_calls: i32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { value: Some(12), missing: None, present: 0, absent: 0, arg_calls: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.present = unwrap_or(s.value, fallback(inout s.arg_calls));
    s.absent = unwrap_or(s.missing, fallback(inout s.arg_calls));
}
