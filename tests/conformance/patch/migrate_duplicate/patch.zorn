patch counter base #{{ir_hash}} {
    migrate CounterState#{{type_hash:CounterState}} -> CounterState (old) {
        return CounterState { count: old.count + 1 };
    }

    migrate CounterState#{{type_hash:CounterState}} -> CounterState (old) {
        return CounterState { count: old.count + 2 };
    }
}
