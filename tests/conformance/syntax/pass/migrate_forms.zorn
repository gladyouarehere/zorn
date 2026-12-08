//! expect: ok
patch counter base #4be1c0a7 {
    migrate Old#9f3a8c12 -> New (old) {
        let copy: Old#9f3a8c12 = old;
        let old_mode = Mode#1234abcd::Idle;
        let inherited = New { ..old };
        match old.mode {
            Mode#1234abcd::Idle => { return New { ..old }; },
            _ => { return New { count: migrate(in old.count), ..old }; }
        }
    }
}
