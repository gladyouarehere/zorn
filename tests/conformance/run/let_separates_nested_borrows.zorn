//! ticks: 1
//! expect-state: {"arena_value":48,"total":5,"live":2}

fn adjust(inout value: i32, was_freed: bool, extra: i32) -> void {
    value += extra + cast<i32>(was_freed);
}

fn bump(inout whole: State) -> i32 {
    whole.total += 1;
    return whole.total;
}

fn keep_total(in total: i32, expected: i32) -> i32 {
    assert total == expected;
    return total;
}

struct State {
    arena: Arena<i32>,
    arena_value: i32,
    total: i32,
    live: usize,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { arena: arena_new(), arena_value: 0, total: 4, live: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    let keep = arena_alloc(inout s.arena, 7);
    let waste = arena_alloc(inout s.arena, 9);
    let allocated = arena_alloc(inout s.arena, 40);
    let freed = arena_free(inout s.arena, waste);
    let extra = s.arena[allocated];
    adjust(inout s.arena[keep], freed, extra);
    let new_total = bump(inout s);
    s.total = keep_total(in s.total, new_total);
    s.arena_value = s.arena[keep];
    s.live = arena_len(in s.arena);
}
