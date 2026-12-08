//! ticks: 1
//! expect-state: {"old":{"some":{"code":7}},"current":{"some":{"code":17}}}

struct Particle {
    code: i32,
}

struct State {
    arena: Arena<Particle>,
    old: Option<Particle>,
    current: Option<Particle>,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { arena: arena_new(), old: None, current: None };
}

fn counter.step(inout s: State, dt: f64) -> void {
    let h = arena_alloc(inout s.arena, Particle { code: 7 });
    s.old = arena_get(in s.arena, h);
    s.arena[h].code += 10;
    s.current = arena_get(in s.arena, h);
}
