patch counter base #{{ir_hash}} {
    fn counter.step(inout s: CounterState, dt: f64) -> void {
        s.count += 10;
    }

    migrate Detached#{{type_hash:Detached}} -> Detached (old) {
        assert false;
        return Detached { value: old.value };
    }
}
