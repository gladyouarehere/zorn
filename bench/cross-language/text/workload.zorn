// Benchmark-only cell. The host supplies the exact corpus in input before timing.
struct State {
    input: Bytes,
    operation: u32,
    checksum: u64,
    accepted: bool,
}
struct Result { accepted: bool, checksum: u64 }
cell text_bench { state: State; caps: []; }
fn text_bench.init() -> State {
    return State { input: bytes_new(), operation: 0, checksum: 0, accepted: false };
}

fn find_checksum(in text: String) -> u64 {
    let needle = string_from("needle");
    let mut pos = 0usize;
    let mut sum = 0u64;
    while true {
        let at = string_find(in text, in needle, pos);
        if is_none(at) { break; }
        let found = unwrap(at);
        sum += cast<u64>(found) + 257;
        pos = found + 6;
    }
    return sum;
}

fn slice_checksum(in text: String) -> u64 {
    let mut pos = 0usize;
    let mut sum = 0u64;
    let n = string_len(in text);
    while pos < n {
        let mut end = pos + 4096;
        if end > n { end = n; }
        while end < n && string_byte(in text, end) >= 128 && string_byte(in text, end) < 192 {
            end += 1;
        }
        let part = string_slice(in text, pos, end);
        sum += cast<u64>(string_len(in part)) + cast<u64>(string_byte(in part, 0));
        pos = end;
    }
    return sum;
}

fn codepoint_checksum(in text: String) -> u64 {
    let mut pos = 0usize;
    let mut sum = 0u64;
    while pos < string_len(in text) {
        sum += cast<u64>(string_char_at(in text, pos));
        pos = string_next(in text, pos);
    }
    return sum;
}

// Four RFC 4180 fields per record; Unicode scalars extend TEXTDATA.
fn csv_checksum(in text: String) -> Result {
    let mut pos = 0usize;
    let n = string_len(in text);
    // 0 field start, 1 unquoted, 2 quoted, 3 closed quote.
    let mut state = 0u32;
    let mut fields = 1u64;
    let mut sum = 0u64;
    while pos < n {
        let c = string_byte(in text, pos);
        if state == 2 {
            if c == 34 {
                if pos + 1 < n && string_byte(in text, pos + 1) == 34 {
                    sum += 34;
                    pos += 1;
                } else {
                    state = 3;
                }
            } else {
                if (c < 32 && c != 13 && c != 10) || c == 127 {
                    return Result { accepted: false, checksum: 0 };
                }
                sum += cast<u64>(c);
            }
        } else if c == 44 {
            fields += 1;
            state = 0;
        } else if c == 13 && pos + 1 < n && string_byte(in text, pos + 1) == 10 {
            if fields != 4 { return Result { accepted: false, checksum: 0 }; }
            sum += fields * 13 + 257;
            fields = 1;
            state = 0;
            pos += 1;
        } else if c == 13 || c == 10 || state == 3 {
            return Result { accepted: false, checksum: 0 };
        } else if c == 34 {
            if state != 0 { return Result { accepted: false, checksum: 0 }; }
            state = 2;
        } else {
            if c < 32 || c == 127 { return Result { accepted: false, checksum: 0 }; }
            state = 1;
            sum += cast<u64>(c);
        }
        pos += 1;
    }
    if state == 2 { return Result { accepted: false, checksum: 0 }; }
    if state != 0 || fields != 1 {
        if fields != 4 { return Result { accepted: false, checksum: 0 }; }
        sum += fields * 13 + 257;
    }
    return Result { accepted: true, checksum: sum };
}

fn matches_at(in text: String, pos: usize, in value: String) -> bool {
    let n = string_len(in value);
    if pos > string_len(in text) || n > string_len(in text) - pos { return false; }
    for i in 0..n {
        if string_byte(in text, pos + i) != string_byte(in value, i) { return false; }
    }
    return true;
}
fn digit(c: u8) -> bool { return c >= 48 && c <= 57; }

// IPv4 - user [timestamp] "METHOD path HTTP/1.1" status bytes\n.
fn log_checksum(in text: String) -> Result {
    let between = string_from(" - ");
    let quote = string_from("] \"");
    let protocol = string_from(" HTTP/1.1\" ");
    let mut pos = 0usize;
    let n = string_len(in text);
    let mut sum = 0u64;
    while pos < n {
        let start = pos;
        for part in 0..4usize {
            let mut digits = 0u32;
            let mut value = 0u32;
            while pos < n && digit(string_byte(in text, pos)) {
                digits += 1;
                if digits > 3 { return Result { accepted: false, checksum: 0 }; }
                value = value * 10 + cast<u32>(string_byte(in text, pos) - 48);
                pos += 1;
            }
            if digits == 0 || value > 255 { return Result { accepted: false, checksum: 0 }; }
            if part < 3 {
                if pos == n || string_byte(in text, pos) != 46 { return Result { accepted: false, checksum: 0 }; }
                pos += 1;
            }
        }
        if !matches_at(in text, pos, in between) { return Result { accepted: false, checksum: 0 }; }
        pos += 3;
        let begin_user = pos;
        while pos < n && string_byte(in text, pos) != 32 && string_byte(in text, pos) != 13 && string_byte(in text, pos) != 10 { pos += 1; }
        if pos == begin_user || pos + 2 > n || string_byte(in text, pos) != 32 || string_byte(in text, pos + 1) != 91 {
            return Result { accepted: false, checksum: 0 };
        }
        pos += 2;
        let begin_date = pos;
        while pos < n && string_byte(in text, pos) != 91 && string_byte(in text, pos) != 93 && string_byte(in text, pos) != 13 && string_byte(in text, pos) != 10 { pos += 1; }
        if pos == begin_date || !matches_at(in text, pos, in quote) { return Result { accepted: false, checksum: 0 }; }
        pos += 3;
        let begin_method = pos;
        while pos < n && string_byte(in text, pos) >= 65 && string_byte(in text, pos) <= 90 { pos += 1; }
        if pos == begin_method || pos == n || string_byte(in text, pos) != 32 { return Result { accepted: false, checksum: 0 }; }
        pos += 1;
        let begin_path = pos;
        while pos < n && string_byte(in text, pos) != 32 && string_byte(in text, pos) != 13 && string_byte(in text, pos) != 10 { pos += 1; }
        if pos == begin_path || !matches_at(in text, pos, in protocol) { return Result { accepted: false, checksum: 0 }; }
        pos += string_len(in protocol);
        let mut status = 0u64;
        for i in 0..3usize {
            if pos == n || !digit(string_byte(in text, pos)) { return Result { accepted: false, checksum: 0 }; }
            status = status * 10 + cast<u64>(string_byte(in text, pos) - 48);
            pos += 1;
        }
        if status < 100 || status > 599 || pos == n || string_byte(in text, pos) != 32 { return Result { accepted: false, checksum: 0 }; }
        pos += 1;
        let begin_count = pos;
        let mut count = 0u64;
        while pos < n && digit(string_byte(in text, pos)) {
            if count > 429496729 { return Result { accepted: false, checksum: 0 }; }
            count = count * 10 + cast<u64>(string_byte(in text, pos) - 48);
            if count > 4294967295 { return Result { accepted: false, checksum: 0 }; }
            pos += 1;
        }
        if pos == begin_count || pos == n || string_byte(in text, pos) != 10 { return Result { accepted: false, checksum: 0 }; }
        pos += 1;
        sum += 257 + status * 13 + count;
        for i in start..pos { sum += cast<u64>(string_byte(in text, i)); }
    }
    return Result { accepted: true, checksum: sum };
}

fn text_bench.step(inout s: State, dt: f64) -> void {
    let mut text = string_new();
    if !string_push_utf8(inout text, in s.input) {
        s.accepted = false;
        s.checksum = 0;
        return;
    }
    s.accepted = true;
    if s.operation == 0 {
        s.checksum = cast<u64>(string_len(in text));
    } else if s.operation == 1 {
        s.checksum = find_checksum(in text);
    } else if s.operation == 2 {
        s.checksum = slice_checksum(in text);
    } else if s.operation == 3 {
        s.checksum = codepoint_checksum(in text);
    } else if s.operation == 4 {
        let result = csv_checksum(in text);
        s.accepted = result.accepted;
        s.checksum = result.checksum;
    } else {
        let result = log_checksum(in text);
        s.accepted = result.accepted;
        s.checksum = result.checksum;
    }
}
