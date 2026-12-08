//! ticks: 1
//! expect-trap: TRAP_STALE_HANDLE in counter.step
//! expect-status: parked
//! expect-state: {"was_freed":true,"still_live":false,"lookup":null,"value":0}

struct State {
    arena: Arena<i32>,
    was_freed: bool,
    still_live: bool,
    lookup: Option<i32>,
    value: i32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { arena: arena_new(), was_freed: false, still_live: true, lookup: Some(5), value: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    let h = arena_alloc(inout s.arena, 7);
    s.was_freed = arena_free(inout s.arena, h);
    s.still_live = arena_contains(in s.arena, h);
    s.lookup = arena_get(in s.arena, h);
    s.value = s.arena[h];
}
