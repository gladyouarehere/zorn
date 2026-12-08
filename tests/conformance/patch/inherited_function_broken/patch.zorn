patch counter base #{{ir_hash}} {
    struct CounterState {
        total: i64,
    }

    fn counter.init() -> CounterState {
        return CounterState { total: 2 };
    }

    fn counter.step(inout s: CounterState, dt: f64) -> void {
        s.total += 1;
    }

    migrate CounterState#{{type_hash:CounterState}} -> CounterState (old) {
        return CounterState { total: old.count };
    }
}
