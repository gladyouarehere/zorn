//! ticks: 1
//! expect-state: {"copy":{"chars":6,"text":"aé\u0000€🙂z"},"points":[97,233,0,8364,128578,122],"widths":[1,2,1,3,4,1],"count":6,"len":12,"zero":0,"empty":{"chars":0,"text":""},"empty_len":0}

// Code points versus bytes (§10.6.18): string_char_at decodes at a boundary, string_next steps to
// the following boundary, and U+0000 is an ordinary code point stored as one zero byte.
struct State {
    copy: String,
    points: [u32; 6],
    widths: [usize; 6],
    count: usize,
    len: usize,
    zero: u8,
    empty: String,
    empty_len: usize,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { copy: string_new(), points: [0; 6], widths: [0; 6], count: 0, len: 0, zero: 9,
        empty: string_from(""), empty_len: 7 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    let text = string_from("aé\0€\u{1F642}z");
    let mut i: usize = 0;
    let mut k: usize = 0;
    while i < string_len(in text) {
        let c = string_char_at(in text, i);
        let next = string_next(in text, i);
        s.points[k] = c;
        s.widths[k] = next - i;
        string_push_char(inout s.copy, c);
        i = next;
        k += 1;
    }
    s.count = string_char_count(in s.copy);
    s.len = string_len(in s.copy);
    s.zero = string_byte(in s.copy, 3);
    s.empty_len = string_len(in s.empty) + string_char_count(in s.empty);
}
