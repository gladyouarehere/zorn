enum Mode {
    Idle,
    Ready,
}

struct ModeState {
    mode: Mode,
    count: i64,
}

cell modes {
    state: ModeState;
    caps: [];
}

fn modes.init() -> ModeState {
    return ModeState { mode: Mode::Ready, count: 0 };
}

fn modes.step(inout s: ModeState, dt: f64) -> void {
    s.count += 1;
}
