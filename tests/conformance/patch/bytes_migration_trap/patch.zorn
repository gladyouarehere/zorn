patch counter base #{{ir_hash}} {
    // The copy traps after it has grown past one capacity step; the old buffer is untouched.
    migrate Log#{{type_hash:Log}} -> Log (old) {
        let mut copy = bytes_new();
        for i in 0..bytes_len(in old.data) {
            bytes_push(inout copy, bytes_get(in old.data, i));
        }
        bytes_push(inout copy, bytes_get(in old.data, bytes_len(in old.data)));
        return Log { data: move copy, ticks: old.ticks };
    }
}
