struct Particle {
    mass: i64,
}

struct ArenaState {
    parts: Arena<Option<Particle>>,
    tracked: Handle<Option<Particle>>,
    stale: Handle<Option<Particle>>,
    empty: Handle<Option<Particle>>,
    observed: i64,
    stale_live: bool,
    empty_filled: bool,
}

cell counter {
    state: ArenaState;
    caps: [];
}

fn counter.init() -> ArenaState {
    let mut parts: Arena<Option<Particle>> = arena_new();
    let stale = arena_alloc(inout parts, Some(Particle { mass: 1 }));
    assert arena_free(inout parts, stale);
    let tracked = arena_alloc(inout parts, Some(Particle { mass: 5 }));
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
        Some(p) => {
            s.parts[s.tracked] = Some(Particle { mass: p.mass + 1 });
            s.observed = p.mass + 1;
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
