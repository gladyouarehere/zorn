patch counter base #{{ir_hash}} {
    struct Note {
        text: String,
        ticks: u64,
    }

    state: Note;

    // The new text is built in the new domain; ticks are kept.
    migrate Log#{{type_hash:Log}} -> Note (old) {
        let mut t = string_from("Grüße ");
        string_push_char(inout t, 0x1F642);
        return Note { text: move t, ticks: old.ticks };
    }

    fn counter.init() -> Note {
        return Note { text: string_new(), ticks: 0 };
    }

    fn counter.step(inout s: Note, dt: f64) -> void {
        s.ticks += 1;
        string_push_str(inout s.text, "!");
    }
}
