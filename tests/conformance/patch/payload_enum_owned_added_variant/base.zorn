enum Store {
    Empty,
    Values(Arena<i64>),
}

struct StoreState {
    store: Store,
    spare: Store,
    total: i64,
}

cell stores {
    state: StoreState;
    caps: [];
}

fn stores.init() -> StoreState {
    let mut values: Arena<i64> = arena_new();
    arena_alloc(inout values, 4);
    arena_alloc(inout values, 5);
    return StoreState { store: Store::Values(move values), spare: Store::Empty, total: 0 };
}

fn stores.step(inout s: StoreState, dt: f64) -> void {
    s.total += 1;
}
