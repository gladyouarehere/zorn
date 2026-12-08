patch counter base #{{ir_hash}} {
    struct Tally {
        total: i64,
    }

    state: Tally;

    fn counter.init() -> Tally {
        return Tally { total: 2 };
    }

    fn counter.step(inout s: Tally, dt: f64) -> void {
        s.total += 1;
    }

    migrate CounterState#{{type_hash:CounterState}} -> Tally (old) {
        return Tally { total: migrate(in old.count) };
    }
}
