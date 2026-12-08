// Live layout change that needs no new capability: the supervisor dispatches it directly.
// The agent fills both placeholders from ONE `inspect` reply.
patch counter base #{{ir_hash}} {
    struct CounterState {
        count: i64,
        step_size: i64,
        multiplier: i64,
    }

    invariant: state.step_size > 0;
    invariant: state.multiplier >= 1;

    migrate CounterState#{{type_hash:CounterState}} -> CounterState (old) {
        return CounterState { multiplier: 2, ..old };
    }

    fn counter.init() -> CounterState {
        return CounterState { count: 0, step_size: 1, multiplier: 2 };
    }

    fn counter.step(inout s: CounterState, dt: f64) -> void {
        s.count = s.count + s.step_size * s.multiplier;
    }
}
