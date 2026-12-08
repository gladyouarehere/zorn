//! ticks: 1
//! expect-state: {"visited":[10,20,25,40],"after":[11,21,26,41],"count":4,"removed":2}

struct State {
    arena: Arena<i32>,
    visited: [i32; 4],
    after: [i32; 4],
    count: usize,
    removed: usize,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { arena: arena_new(), visited: [0; 4], after: [0; 4], count: 0, removed: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    arena_alloc(inout s.arena, 10);
    let gap = arena_alloc(inout s.arena, 99);
    let replaced = arena_alloc(inout s.arena, 30);
    arena_alloc(inout s.arena, 40);
    assert arena_free(inout s.arena, gap);
    for h in handles(in s.arena) {
        let value = s.arena[h];
        if value == 10 {
            assert arena_free(inout s.arena, replaced);
            arena_alloc(inout s.arena, 25);
            arena_alloc(inout s.arena, 20);
        }
        s.visited[s.count] = value;
        s.arena[h] += 1;
        s.count += 1;
    }
    let mut i: usize = 0;
    for h in handles(in s.arena) {
        s.after[i] = s.arena[h];
        i += 1;
    }
    s.removed = cast<usize>(!arena_contains(in s.arena, gap)) + cast<usize>(!arena_contains(in s.arena, replaced));
}
