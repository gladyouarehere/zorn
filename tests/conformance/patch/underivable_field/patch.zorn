patch counter base #{{ir_hash}} {
    struct CounterState {
        count: i64,
        boost: i64,
    }

    fn counter.init() -> CounterState {
        return CounterState { count: 2, boost: 3 };
    }

    migrate CounterState#{{type_hash:CounterState}} -> CounterState (old) {
        return CounterState { ..old };
    }
}
