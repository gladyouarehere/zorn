// A real cell for bench_host's owned-value callbacks and reflective clone.
enum CopyValue { Number(u64), Empty }
enum OwnedValue { Text(String), Empty }

struct State {
    checksum: u64,
    ticks: u64,
    raw: Bytes,
    text: String,
    lines: Seq<String>,
    number: CopyValue,
    absent: CopyValue,
    owned: OwnedValue,
    empty_owned: OwnedValue,
    values: Arena<u64>,
    first: Handle<u64>,
    last: Handle<u64>,
}

cell owned {
    state: State;
    caps: [];
}

fn owned.init() -> State {
    let mut raw = bytes_new();
    for i in 0u8..20u8 { bytes_push(inout raw, i); }
    let mut lines: Seq<String> = seq_new();
    seq_push(inout lines, string_from("α"));
    seq_push(inout lines, string_from("beta"));
    seq_push(inout lines, string_from("🌍"));
    let mut values: Arena<u64> = arena_new();
    let first = arena_alloc(inout values, 7);
    let hole = arena_alloc(inout values, 99);
    let last = arena_alloc(inout values, 11);
    assert arena_free(inout values, hole);
    return State {
        checksum: 0, ticks: 0, raw: move raw, text: string_from("Grüße\0"),
        lines: move lines, number: CopyValue::Number(37), absent: CopyValue::Empty,
        owned: OwnedValue::Text(string_from("enum ✓")), empty_owned: OwnedValue::Empty,
        values: move values, first: first, last: last,
    };
}

fn number_value(value: CopyValue) -> u64 {
    match value {
        CopyValue::Number(n) => { return n; },
        CopyValue::Empty => { return 0; },
    }
}

fn owned.step(inout s: State, _dt: f64) -> void {
    s.ticks += 1;
    bytes_push(inout s.raw, truncate<u8>(s.ticks));
    string_push_str(inout s.text, "!");
    let first_line = seq_remove(inout s.lines, 0);
    seq_push(inout s.lines, move first_line);
    s.checksum = s.ticks * 100000
        + cast<u64>(bytes_len(in s.raw)) * 1000
        + cast<u64>(string_len(in s.text)) * 100
        + cast<u64>(string_byte(in s.lines[0], 0))
        + cast<u64>(string_byte(in s.lines[1], 0)) * 2
        + cast<u64>(string_byte(in s.lines[2], 0)) * 3
        + number_value(s.number) + number_value(s.absent)
        + s.values[s.first] + s.values[s.last]
        + cast<u64>(bytes_get(in s.raw, 19));
}
