patch counter base #{{ir_hash}} {
    // Bytes and String have distinct type hashes and no derived conversion (§10.6.18).
    struct Log {
        data: String,
        ticks: u64,
    }

    fn counter.init() -> Log {
        return Log { data: string_new(), ticks: 0 };
    }

    fn counter.step(inout s: Log, dt: f64) -> void {
        s.ticks += 1;
    }
}
