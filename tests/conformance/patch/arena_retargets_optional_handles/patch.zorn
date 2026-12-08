patch counter base #{{ir_hash}} {
    struct Grain {
        weight: i64,
    }

    struct ArenaState {
        parts: Arena<Option<Grain>>,
        tracked: Handle<Option<Grain>>,
        stale: Handle<Option<Grain>>,
        empty: Handle<Option<Grain>>,
        observed: i64,
        stale_live: bool,
        empty_filled: bool,
    }

    fn counter.init() -> ArenaState {
        let mut parts: Arena<Option<Grain>> = arena_new();
        let stale = arena_alloc(inout parts, Some(Grain { weight: 2 }));
        assert arena_free(inout parts, stale);
        let tracked = arena_alloc(inout parts, Some(Grain { weight: 10 }));
        let empty = arena_alloc(inout parts, None);
        return ArenaState {
            parts: move parts,
            tracked: tracked,
            stale: stale,
            empty: empty,
            observed: 0,
            stale_live: true,
            empty_filled: true,
        };
    }

    fn counter.step(inout s: ArenaState, dt: f64) -> void {
        match s.parts[s.tracked] {
            Some(g) => {
                s.parts[s.tracked] = Some(Grain { weight: g.weight + 1 });
                s.observed = g.weight + 1;
            }
            None => {}
        }
        match arena_get(in s.parts, s.stale) {
            None => { s.stale_live = false; }
            _ => { s.stale_live = true; }
        }
        match s.parts[s.empty] {
            None => { s.empty_filled = false; }
            _ => { s.empty_filled = true; }
        }
    }

    migrate Particle#{{type_hash:Particle}} -> Grain (old) {
        return Grain { weight: old.mass * 2 };
    }
}
