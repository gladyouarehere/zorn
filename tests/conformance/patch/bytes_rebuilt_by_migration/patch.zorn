patch counter base #{{ir_hash}} {
    // A user migration reads the old buffer through `in old.data` and builds a new one.
    migrate Log#{{type_hash:Log}} -> Log (old) {
        let mut reversed = bytes_new();
        let n = bytes_len(in old.data);
        for i in 0..n {
            bytes_push(inout reversed, bytes_get(in old.data, n - 1 - i));
        }
        return Log { data: move reversed, ticks: old.ticks };
    }
}
