patch counter base #{{ir_hash}} {
    struct CounterState {
        count: i64,
        step_size: i64,
        multiplier: i64,
    }

    invariant: state.step_size > 0;
    invariant: state.multiplier >= 1;

    migrate CounterState#{{type_hash:CounterState}} -> CounterState (old) {
        return CounterState { multiplier: old.count + 9223372036854775807, ..old };
    }

    fn counter.init() -> CounterState {
        return CounterState { count: 41, step_size: 1, multiplier: 3 };
    }

    fn counter.step(inout s: CounterState, dt: f64) -> void {
        s.count = s.count + 2 * s.multiplier;
    }
}
