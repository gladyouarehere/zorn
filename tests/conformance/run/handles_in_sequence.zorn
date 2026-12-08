//! ticks: 1
//! expect-state: {"visits":1,"index_reads":1}

struct State { visits: usize, index_reads: usize }
cell counter { state: State; }

fn index(inout s: State) -> usize {
    s.index_reads += 1;
    return 0;
}

fn counter.init() -> State {
    return State { visits: 0, index_reads: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    let mut full: Arena<u32> = arena_new();
    arena_alloc(inout full, 10);
    arena_alloc(inout full, 20);
    let mut rows: Seq<Arena<u32>> = seq_new();
    let mut spare: Seq<Arena<u32>> = seq_new();
    seq_push(inout rows, move full);
    seq_push(inout spare, arena_new());
    for h in handles(in rows[index(inout s)]) {
        s.visits += 1;
        swap(inout rows, inout spare);
    }
}
