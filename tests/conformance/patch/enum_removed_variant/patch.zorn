patch counter base #{{ir_hash}} {
    enum Mode {
        Idle,
        Ready,
    }

    fn counter.init() -> CounterState {
        return CounterState { mode: Mode::Idle };
    }

    migrate Mode#{{type_hash:Mode}} -> Mode (old) {
        match old {
            Mode#{{type_hash:Mode}}::Idle => {
                return Mode::Idle;
            },
            Mode#{{type_hash:Mode}}::Retired => {
                return Mode::Ready;
            },
            Mode#{{type_hash:Mode}}::Ready => {
                return Mode::Ready;
            },
        }
    }
}
