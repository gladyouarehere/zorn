patch counter base #{{ir_hash}} {
    fn counter.step(inout s: CounterState, dt: f64) -> void {
        s.count = 999;
        let zero = s.step_size - 1;
        s.count = s.count / zero;
    }
}
