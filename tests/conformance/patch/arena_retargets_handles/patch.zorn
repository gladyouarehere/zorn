patch counter base #{{ir_hash}} {
    struct Grain {
        weight: i64,
    }

    struct ArenaState {
        parts: Arena<Grain>,
        tracked: Handle<Grain>,
        observed: i64,
    }

    fn counter.init() -> ArenaState {
        let mut parts: Arena<Grain> = arena_new();
        let tracked = arena_alloc(inout parts, Grain { weight: 5 });
        return ArenaState { parts: move parts, tracked: tracked, observed: 0 };
    }

    fn counter.step(inout s: ArenaState, dt: f64) -> void {
        s.parts[s.tracked].weight += 1;
        s.observed = s.parts[s.tracked].weight;
    }

    migrate Particle#{{type_hash:Particle}} -> Grain (old) {
        return Grain { weight: old.mass * 2 };
    }
}
