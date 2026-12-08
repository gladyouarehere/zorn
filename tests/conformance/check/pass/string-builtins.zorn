//! expect: ok

// Every UTF-8 text built-in of DESIGN.md §10.6.18 with its argument markers and result type.
struct State {
    text: String,
    found: Option<usize>,
    raw: Bytes,
}

cell c {
    state: State;
    caps: [stdout];
}

fn c.init() -> State {
    return State { text: string_from("Grüße"), found: None, raw: bytes_new() };
}

fn c.step(inout s: State, dt: f64) caps [stdout] -> void {
    let mut t = string_new();
    string_push_str(inout t, "é");
    string_append(inout t, in s.text);
    string_push_char(inout t, 0x1F642);
    let bytes: usize = string_len(in t);
    let chars: usize = string_char_count(in t);
    let first: u8 = string_byte(in t, 0);
    let c: u32 = string_char_at(in t, 0);
    let next: usize = string_next(in t, 0);
    let part: String = string_slice(in t, 0, next);
    s.found = string_find(in t, in part, 0);
    let same: bool = string_eq(in t, in s.text);
    let order: i32 = string_cmp(in t, in string_from("Z"));
    let valid: bool = string_push_utf8(inout t, in s.raw);
    let replaced: usize = string_push_utf8_lossy(inout t, in s.raw);
    s.raw = string_to_bytes(in t);
    string_clear(inout t);
    println(in t);
    println("done");
}
