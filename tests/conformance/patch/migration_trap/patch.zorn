patch counter base #{{ir_hash}} {
    migrate CounterState#{{type_hash:CounterState}} -> CounterState (old) {
        assert old.count != 4;
        return CounterState { count: old.count + 7 };
    }
}
