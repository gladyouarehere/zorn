patch counter base #{{ir_hash}} {
    migrate CounterState#{{type_hash:CounterState}} -> CounterState (old) {
        old.count = 0;
        return CounterState { count: old.count };
    }
}
