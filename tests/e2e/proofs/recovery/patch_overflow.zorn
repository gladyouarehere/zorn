patch counter base #{{ir_hash}} {
    fn counter.step(inout s: CounterState, dt: f64) -> void {
        s.count = 999;
        s.count = s.count + 9223372036854775807;
    }
}
