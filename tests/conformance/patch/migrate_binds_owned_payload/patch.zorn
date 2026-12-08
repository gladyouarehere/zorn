patch stores base #{{ir_hash}} {
    enum Store {
        Empty,
        Values(Arena<i64>),
        Sealed(u32),
    }

    migrate Store#{{type_hash:Store}} -> Store (old) {
        match old {
            Store#{{type_hash:Store}}::Values(values) => { return Store::Sealed(1u32); },
            Store#{{type_hash:Store}}::Empty => { return Store::Empty; },
        }
    }
}
