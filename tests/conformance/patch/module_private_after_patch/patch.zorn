patch counter base #{{ir_hash}} {
    // The merged program is checked for visibility: the root cannot call a private helper.
    fn counter.step(inout s: State, dt: f64) -> void {
        s.tally.words = text::helper(s.tally.words);
    }
}
