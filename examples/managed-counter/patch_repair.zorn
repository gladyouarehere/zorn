// Source repair of the parked counter: reset the count. The supervisor dispatches it like any
// grant-free patch; its probation step runs and the cell continues. A cell that is still
// parked afterwards is resumed by the operator, which checks the invariants first.
patch counter base #{{ir_hash}} {
    migrate CounterState#{{type_hash:CounterState}} -> CounterState (old) {
        return CounterState { count: 0, ..old };
    }
}
