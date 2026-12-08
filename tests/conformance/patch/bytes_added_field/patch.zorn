patch counter base #{{ir_hash}} {
    struct Log {
        data: Bytes,
        ticks: u64,
        kept: usize,
    }

    fn counter.init() -> Log {
        return Log { data: bytes_new(), ticks: 0, kept: 0 };
    }

    // `..old` copies the buffer: every Bytes has the same type hash (DESIGN.md §10.6.2).
    migrate Log#{{type_hash:Log}} -> Log (old) {
        return Log { kept: bytes_len(in old.data), ..old };
    }
}
