patch counter base #{{ir_hash}} {
    // The copy grows past one capacity step and then slices inside "ë": the patch is rejected
    // and the old text is untouched.
    migrate Note#{{type_hash:Note}} -> Note (old) {
        let mut copy = string_new();
        string_append(inout copy, in old.text);
        string_append(inout copy, in old.text);
        let broken = string_slice(in old.text, 0, 3);
        return Note { text: move copy, ticks: old.ticks + cast<u64>(string_len(in broken)) };
    }
}
