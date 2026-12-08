patch counter base #{{ir_hash}} {
    struct Particle {
        mass: i64,
        weight: i64,
    }

    fn counter.init() -> ArenaState {
        let mut parts: Arena<Particle> = arena_new();
        let first = arena_alloc(inout parts, Particle { mass: 5, weight: 6 });
        let stale = arena_alloc(inout parts, Particle { mass: 30, weight: 31 });
        assert arena_free(inout parts, stale);
        let other = arena_alloc(inout parts, Particle { mass: 70, weight: 71 });
        return ArenaState {
            parts: move parts,
            first: first,
            other: Some(other),
            stale: stale,
            total: 0,
            reused: [None; 2],
        };
    }

    migrate Particle#{{type_hash:Particle}} -> Particle (old) {
        return Particle { weight: old.mass + 1, ..old };
    }

    fn counter.step(inout s: ArenaState, dt: f64) -> void {
        assert !arena_contains(in s.parts, s.stale);
        s.total = s.parts[s.first].weight + s.parts[unwrap(s.other)].weight;
        let next_a = arena_alloc(inout s.parts, Particle { mass: 20, weight: 21 });
        let next_b = arena_alloc(inout s.parts, Particle { mass: 10, weight: 11 });
        s.reused = [Some(next_a), Some(next_b)];
    }
}
