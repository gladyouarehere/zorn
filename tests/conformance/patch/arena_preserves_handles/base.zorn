struct Particle {
    mass: i64,
}

struct ArenaState {
    parts: Arena<Particle>,
    first: Handle<Particle>,
    other: Option<Handle<Particle>>,
    stale: Handle<Particle>,
    total: i64,
    reused: [Option<Handle<Particle>>; 2],
}

cell counter {
    state: ArenaState;
    caps: [];
}

fn counter.init() -> ArenaState {
    let mut parts: Arena<Particle> = arena_new();
    let first = arena_alloc(inout parts, Particle { mass: 5 });
    let hole_a = arena_alloc(inout parts, Particle { mass: 10 });
    let hole_b = arena_alloc(inout parts, Particle { mass: 20 });
    let stale = arena_alloc(inout parts, Particle { mass: 30 });
    assert arena_free(inout parts, stale);
    let other = arena_alloc(inout parts, Particle { mass: 70 });
    assert arena_free(inout parts, hole_a);
    assert arena_free(inout parts, hole_b);
    return ArenaState {
        parts: move parts,
        first: first,
        other: Some(other),
        stale: stale,
        total: 0,
        reused: [None; 2],
    };
}

fn counter.step(inout s: ArenaState, dt: f64) -> void {
    s.parts[s.first].mass += 1;
}
