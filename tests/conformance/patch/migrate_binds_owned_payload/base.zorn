enum Store {
    Empty,
    Values(Arena<i64>),
}

struct StoreState {
    store: Store,
    version: u32,
}

cell stores {
    state: StoreState;
    caps: [];
}

fn stores.init() -> StoreState {
    let values: Arena<i64> = arena_new();
    return StoreState { store: Store::Values(move values), version: 1u32 };
}

fn stores.step(inout s: StoreState, dt: f64) -> void {
}
