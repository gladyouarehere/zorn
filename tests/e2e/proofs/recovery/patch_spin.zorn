patch counter base #{{ir_hash}} {
    fn counter.step(inout s: CounterState, dt: f64) -> void {
        if s.step_size == 1 {
            s.count = 999;
            while s.step_size == 1 {
                continue;
            }
        }
        s.count = s.count + s.step_size;
    }
}
