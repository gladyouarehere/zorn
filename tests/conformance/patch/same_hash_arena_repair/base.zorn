struct Particle {
    mass: i64,
}

struct ArenaState {
    parts: Arena<Particle>,
    tracked: Handle<Particle>,
    observed: i64,
}

cell counter {
    state: ArenaState;
    caps: [];
}

fn counter.init() -> ArenaState {
    let mut parts: Arena<Particle> = arena_new();
    let discarded = arena_alloc(inout parts, Particle { mass: 1 });
    assert arena_free(inout parts, discarded);
    let tracked = arena_alloc(inout parts, Particle { mass: 5 });
    return ArenaState { parts: move parts, tracked: tracked, observed: 0 };
}

fn counter.step(inout s: ArenaState, dt: f64) -> void {
    s.parts[s.tracked].mass += 1;
    s.observed = s.parts[s.tracked].mass;
}
