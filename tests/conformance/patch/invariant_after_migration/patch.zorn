patch counter base #{{ir_hash}} {
    migrate CounterState#{{type_hash:CounterState}} -> CounterState (old) {
        return CounterState { count: -old.count };
    }

    fn counter.step(inout s: CounterState, dt: f64) -> void {
        s.count = 10;
    }
}
