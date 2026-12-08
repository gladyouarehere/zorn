//! ticks: 1
//! expect-state: {"false_int":0,"true_int":1,"first_code":0,"last_code":2,"first":"Off","last":"Active"}

enum Mode { Off, Idle, Active }

struct State {
    on: bool,
    false_int: i8,
    true_int: u64,
    first_code: u32,
    last_code: u32,
    first: Mode,
    last: Mode,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State {
        on: true,
        false_int: 3,
        true_int: 3,
        first_code: 3,
        last_code: 3,
        first: Mode::Idle,
        last: Mode::Idle,
    };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.false_int = cast<i8>(!s.on);
    s.true_int = cast<u64>(s.on);
    s.first_code = cast<u32>(Mode::Off);
    s.last_code = cast<u32>(Mode::Active);
    s.first = cast<Mode>(s.first_code);
    s.last = cast<Mode>(s.last_code);
}
