patch modes base #{{ir_hash}} {
    enum Mode {
        Idle,
        Busy(i64),
        Ready,
    }

    fn modes.step(inout s: ModeState, dt: f64) -> void {
        match s.mode {
            Mode::Ready => { s.mode = Mode::Busy(s.count); },
            Mode::Busy(n) => { s.count += n; },
            Mode::Idle => {},
        }
    }
}
