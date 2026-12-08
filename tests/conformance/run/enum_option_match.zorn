//! ticks: 1
//! expect-state: {"chosen":"Active","seen_present":28,"seen_absent":11,"seen_wildcard":9,"tested":true}

enum Mode { Off, Idle, Active }

fn option_value(value: Option<i32>) -> i32 {
    match value {
        Some(x) => { return x * 2; },
        None => { return 11; },
    }
}

fn mode_code(mode: Mode) -> i32 {
    match mode {
        Mode::Off => { return 1; },
        Mode::Idle => { return 2; },
        Mode::Active => { return 3; },
    }
}

struct State {
    chosen: Mode,
    present: Option<i32>,
    absent: Option<i32>,
    seen_present: i32,
    seen_absent: i32,
    seen_wildcard: i32,
    tested: bool,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State {
        chosen: Mode::Off,
        present: Some(14),
        absent: None,
        seen_present: 0,
        seen_absent: 0,
        seen_wildcard: 0,
        tested: false,
    };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.chosen = Mode::Active;
    s.seen_present = option_value(s.present);
    s.seen_absent = option_value(s.absent);
    match s.chosen {
        Mode::Off => { s.seen_wildcard = 1; },
        _ => { s.seen_wildcard = 9; },
    }
    s.tested = is_some(s.present) && is_none(s.absent) && s.chosen != Mode::Idle && mode_code(s.chosen) == 3;
}
