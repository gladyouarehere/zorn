//! ticks: 1
//! expect-trap: TRAP_STALE_HANDLE in counter.step
//! expect-status: parked
//! expect-state: {"old":{"some":{"index":0,"gen":1}},"replacement":{"some":{"index":0,"gen":3}},"old_value":null,"new_value":9}

struct State {
    arena: Arena<i32>,
    old: Option<Handle<i32>>,
    replacement: Option<Handle<i32>>,
    old_value: Option<i32>,
    new_value: i32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { arena: arena_new(), old: None, replacement: None, old_value: Some(5), new_value: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    let old = arena_alloc(inout s.arena, 7);
    assert arena_free(inout s.arena, old);
    let replacement = arena_alloc(inout s.arena, 9);
    s.old = Some(old);
    s.replacement = Some(replacement);
    s.old_value = arena_get(in s.arena, old);
    s.new_value = s.arena[replacement];
    s.arena[old] = 13;
}
