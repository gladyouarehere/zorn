//! ticks: 2
//! expect-state: {"lines":[{"chars":1,"text":"β"}],"last":{"Text":{"chars":1,"text":"α"}},"bytes":4}

enum Entry {
    Empty,
    Text(String),
}

struct State {
    lines: Seq<String>,
    last: Entry,
    bytes: usize,
}

cell notes {
    state: State;
    caps: [];
}

fn notes.init() -> State {
    let mut lines: Seq<String> = seq_new();
    seq_push(inout lines, string_from("α"));
    seq_push(inout lines, string_from("β"));
    return State { lines: move lines, last: Entry::Text(string_from("old")), bytes: 0 };
}

fn notes.step(inout s: State, dt: f64) -> void {
    if seq_len(in s.lines) == 2 {
        let text = seq_remove(inout s.lines, 0);
        s.last = Entry::Text(move text);
    }
    seq_push(inout s.lines, string_from("🌍"));
    let entry = Entry::Text(seq_remove(inout s.lines, 1));
    match move entry {
        Entry::Text(text) => { s.bytes = string_len(in text); },
        Entry::Empty => { assert false; },
    }
}
