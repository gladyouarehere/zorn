patch counter base #{{ir_hash}} {
    // Bytes and String have distinct type hashes: the conversion is written, not derived, and
    // the user decides how ill-formed input is treated.
    struct Log {
        data: String,
        ticks: u64,
    }

    migrate Log#{{type_hash:Log}} -> Log (old) {
        let mut text = string_new();
        let replaced = string_push_utf8_lossy(inout text, in old.data);
        return Log { data: move text, ticks: old.ticks + cast<u64>(replaced) * 100 };
    }

    fn counter.init() -> Log {
        return Log { data: string_new(), ticks: 0 };
    }

    fn counter.step(inout s: Log, dt: f64) -> void {
        s.ticks += 1;
        string_push_char(inout s.data, 0xE9);
    }
}
