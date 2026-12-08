// Code-only change (no layout change, no new capability): ten times faster.
// The demo submits it while the daemon crashes, to show how an uncertain result is resolved.
patch counter base #{{ir_hash}} {
    fn counter.step(inout s: CounterState, dt: f64) -> void {
        s.count = s.count + 10 * s.step_size * s.multiplier;
    }
}
