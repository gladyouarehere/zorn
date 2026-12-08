//! ticks: 1
//! expect-state: {"visits":2,"seen":[5,13],"live":2}

struct State {
    arena: Arena<i32>,
    seen: [i32; 2],
    visits: usize,
    live: usize,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { arena: arena_new(), seen: [0; 2], visits: 0, live: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    arena_alloc(inout s.arena, 5);
    let removed = arena_alloc(inout s.arena, 7);
    arena_alloc(inout s.arena, 13);
    for h in handles(in s.arena) {
        let value = s.arena[h];
        if value == 5 {
            assert arena_free(inout s.arena, removed);
        }
        s.seen[s.visits] = value;
        s.visits += 1;
    }
    s.live = arena_len(in s.arena);
}
