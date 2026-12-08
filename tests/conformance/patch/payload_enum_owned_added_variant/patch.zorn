patch stores base #{{ir_hash}} {
    enum Store {
        Sealed(u32),
        Empty,
        Values(Arena<i64>),
    }

    fn stores.step(inout s: StoreState, dt: f64) -> void {
        s.spare = Store::Sealed(2u32);
        s.total += 10;
    }
}
