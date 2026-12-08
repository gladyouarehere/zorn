patch counter base #{{ir_hash}} {
    migrate ArenaState#{{type_hash:ArenaState}} -> ArenaState (old) {
        let mut parts: Arena<Particle> = arena_new();
        let tracked = arena_alloc(inout parts, old.parts[old.tracked]);
        return ArenaState { parts: move parts, tracked: tracked, observed: old.observed };
    }
}
