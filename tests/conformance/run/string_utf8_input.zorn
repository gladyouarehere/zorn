//! ticks: 1
//! expect-state: {"text":{"chars":2,"text":"ok"},"valid":false,"good":true,"lossy":{"chars":7,"text":"a����bé"},"replaced":4,"raw":{"len":4,"hex":"6fc3a96b"}}

// Bytes become text only through validation (§10.6.18): an ill-formed buffer is refused as a
// value and leaves the text unchanged, or each maximal subpart is replaced by U+FFFD.
struct State {
    text: String,
    valid: bool,
    good: bool,
    lossy: String,
    replaced: usize,
    raw: Bytes,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { text: string_from("ok"), valid: true, good: false, lossy: string_new(), replaced: 0, raw: bytes_new() };
}

fn counter.step(inout s: State, dt: f64) -> void {
    // 'a', a surrogate encoding (three maximal subparts), a lone continuation byte, 'b', "é".
    let mut bad = bytes_new();
    bytes_push(inout bad, 0x61);
    bytes_push(inout bad, 0xED);
    bytes_push(inout bad, 0xA0);
    bytes_push(inout bad, 0x80);
    bytes_push(inout bad, 0x80);
    bytes_push(inout bad, 0x62);
    bytes_push(inout bad, 0xC3);
    bytes_push(inout bad, 0xA9);
    s.valid = string_push_utf8(inout s.text, in bad);
    s.replaced = string_push_utf8_lossy(inout s.lossy, in bad);
    let mut fine = string_new();
    s.good = string_push_utf8(inout fine, in string_to_bytes(in string_from("o")));
    string_push_str(inout fine, "ék");
    s.raw = string_to_bytes(in fine);
}
