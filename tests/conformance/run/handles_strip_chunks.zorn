//! ticks: 1
//! expect-state: {"visits":6667,"sum":33330000,"live":6667}

// `for h in handles(...)` is strip-mined like a counted loop with a run-time bound (DESIGN.md
// §7.4): every live slot is still visited once when the slot bound spans several chunks of
// K = 4096 slots and freed slots sit at chunk boundaries.

struct State {
    arena: Arena<u32>,
    visits: u32,
    sum: u64,
    live: usize,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { arena: arena_new(), visits: 0, sum: 0, live: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    for i in 0u32..10000 {
        arena_alloc(inout s.arena, i);
    }
    for h in handles(in s.arena) {
        if s.arena[h] % 3 == 2 {
            assert arena_free(inout s.arena, h);
        }
    }
    for h in handles(in s.arena) {
        s.sum += cast<u64>(s.arena[h]);
        s.visits += 1;
    }
    s.live = arena_len(in s.arena);
    // Empty the arena so the observed state stays small.
    for h in handles(in s.arena) {
        assert arena_free(inout s.arena, h);
    }
}
