// DELIBERATE FAULT for the demo: move the count close to the top of i64. The next ticks
// overflow, which traps and parks the cell with its state intact. Never do this to a real service.
patch counter base #{{ir_hash}} {
    migrate CounterState#{{type_hash:CounterState}} -> CounterState (old) {
        return CounterState { count: 9223372036854775000, ..old };
    }
}
