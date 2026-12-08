//! ticks: 1
//! expect-state: {"text":{"chars":12,"text":"Grüße, Zoë 🙂"},"bytes":18,"chars":12,"at":9,"missing":true,"empty_at":9,"late":true,"name":{"chars":3,"text":"Zoë"},"same":true,"order":1,"prefix_order":-1}

// UTF-8 text (DESIGN.md §10.6.18): join literals and runtime text, search by byte offset, copy a
// slice between boundaries and compare by bytes.
struct State {
    text: String,
    bytes: usize,
    chars: usize,
    at: usize,
    missing: bool,
    empty_at: usize,
    late: bool,
    name: String,
    same: bool,
    order: i32,
    prefix_order: i32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { text: string_new(), bytes: 0, chars: 0, at: 0, missing: false, empty_at: 0, late: false,
        name: string_new(), same: false, order: 0, prefix_order: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    let greeting = string_from("Grüße, ");
    string_append(inout s.text, in greeting);
    string_push_str(inout s.text, "Zoë ");
    string_push_char(inout s.text, 0x1F642);
    s.bytes = string_len(in s.text);
    s.chars = string_char_count(in s.text);
    s.at = unwrap(string_find(in s.text, in string_from("Zoë"), 0));
    s.missing = is_none(string_find(in s.text, in string_from("zoë"), 0));
    // An empty pattern finds the first boundary at or after `from`; byte 9 already is one.
    s.empty_at = unwrap(string_find(in s.text, in string_new(), 9));
    s.late = is_none(string_find(in s.text, in string_from("Zoë"), 10));
    s.name = string_slice(in s.text, s.at, s.at + 4);
    s.same = string_eq(in s.name, in string_from("Zoë"));
    s.order = string_cmp(in s.name, in string_from("Zoe\u{308}"));
    s.prefix_order = string_cmp(in string_from("Zo"), in s.name);
}
