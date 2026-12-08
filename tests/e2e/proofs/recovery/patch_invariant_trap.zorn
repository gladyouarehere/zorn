patch counter base #{{ir_hash}} {
    invariant: state.step_size == 1 || 100 / (state.step_size - 1) > 0;
    invariant: positive_ratio(in state);

    fn positive_ratio(in state: CounterState) -> bool {
        return 100 / (state.step_size - 1) > 0;
    }
}
