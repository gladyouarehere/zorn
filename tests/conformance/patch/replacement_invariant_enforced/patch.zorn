patch counter base #{{ir_hash}} {
    invariant: state.count <= 4;

    fn counter.step(inout s: CounterState, dt: f64) -> void {
        s.count += 10;
    }
}
