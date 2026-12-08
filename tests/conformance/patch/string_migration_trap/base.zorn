struct Note {
    text: String,
    ticks: u64,
}

cell counter {
    state: Note;
    caps: [];
}

fn counter.init() -> Note {
    return Note { text: string_from("Zoë"), ticks: 0 };
}

fn counter.step(inout s: Note, dt: f64) -> void {
    s.ticks += 1;
    string_push_char(inout s.text, 0x1F642);
}
