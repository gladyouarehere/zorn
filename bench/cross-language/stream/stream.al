import textmap;
import http;

struct State {
    input: Bytes,
    output: Bytes,
    operation: u32,
    valid: bool,
}

cell stream { state: State; caps: []; }

fn stream.init() -> State {
    return State { input: bytes_new(), output: bytes_new(), operation: 0, valid: true };
}

struct Scanner {
    counts: textmap::Map,
    word: String,
    scalar: u32,
    minimum: u32,
    remaining: u32,
}

fn whitespace(c: u32) -> bool {
    return (c >= 9 && c <= 13) || c == 32 || c == 0x85 || c == 0xA0
        || c == 0x1680 || (c >= 0x2000 && c <= 0x200A)
        || c == 0x2028 || c == 0x2029 || c == 0x202F || c == 0x205F || c == 0x3000;
}

fn finish_word(inout scanner: Scanner) -> void {
    if string_len(in scanner.word) == 0 { return; }
    match textmap::index(in scanner.counts, in scanner.word) {
        Some(i) => {
            scanner.counts.entries[i].value += 1;
            string_clear(inout scanner.word);
        }
        None => {
            let mut word = string_new();
            swap(inout word, inout scanner.word);
            textmap::insert(inout scanner.counts, textmap::Entry { key: move word, value: 1 });
        }
    }
}

fn accept_scalar(inout scanner: Scanner, c: u32) -> void {
    if whitespace(c) {
        finish_word(inout scanner);
    } else {
        string_push_char(inout scanner.word, c);
    }
}

fn scan_byte(inout scanner: Scanner, byte: u8) -> bool {
    let b = cast<u32>(byte);
    if scanner.remaining != 0 {
        if b < 0x80 || b > 0xBF { return false; }
        scanner.scalar = (scanner.scalar << 6) | (b & 0x3F);
        scanner.remaining -= 1;
        if scanner.remaining == 0 {
            let c = scanner.scalar;
            if c < scanner.minimum || c > 0x10FFFF || (c >= 0xD800 && c <= 0xDFFF) {
                return false;
            }
            accept_scalar(inout scanner, c);
        }
        return true;
    }
    if b < 0x80 {
        accept_scalar(inout scanner, b);
    } else if b >= 0xC2 && b <= 0xDF {
        scanner.scalar = b & 0x1F;
        scanner.minimum = 0x80;
        scanner.remaining = 1;
    } else if b >= 0xE0 && b <= 0xEF {
        scanner.scalar = b & 0x0F;
        scanner.minimum = 0x800;
        scanner.remaining = 2;
    } else if b >= 0xF0 && b <= 0xF4 {
        scanner.scalar = b & 0x07;
        scanner.minimum = 0x10000;
        scanner.remaining = 3;
    } else {
        return false;
    }
    return true;
}

fn sift(in counts: textmap::Map, inout order: Seq<usize>, start: usize, end: usize) -> void {
    let mut parent = start;
    while parent < end / 2 {
        let mut child = parent * 2 + 1;
        if child + 1 < end && string_cmp(in counts.entries[order[child]].key, in counts.entries[order[child + 1]].key) < 0 {
            child += 1;
        }
        if string_cmp(in counts.entries[order[parent]].key, in counts.entries[order[child]].key) >= 0 { return; }
        let previous = order[parent];
        order[parent] = order[child];
        order[child] = previous;
        parent = child;
    }
}

fn sorted_order(in counts: textmap::Map) -> Seq<usize> {
    let mut order: Seq<usize> = seq_new();
    let length = textmap::len(in counts);
    for i in 0..length { seq_push(inout order, i); }
    let mut start = length / 2;
    while start > 0 {
        start -= 1;
        sift(in counts, inout order, start, length);
    }
    let mut end = length;
    while end > 1 {
        end -= 1;
        let previous = order[0];
        order[0] = order[end];
        order[end] = previous;
        sift(in counts, inout order, 0, end);
    }
    return move order;
}

fn append(inout out: Bytes, in data: Bytes, start: usize, end: usize) -> void {
    for i in start..end { bytes_push(inout out, bytes_get(in data, i)); }
}

fn words(in data: Bytes, inout out: Bytes) -> bool {
    let mut scan = Scanner { counts: textmap::new(), word: string_new(), scalar: 0, minimum: 0, remaining: 0 };
    for i in 0..bytes_len(in data) {
        if !scan_byte(inout scan, bytes_get(in data, i)) { return false; }
    }
    if scan.remaining != 0 { return false; }
    finish_word(inout scan);
    let order = sorted_order(in scan.counts);
    for i in 0..seq_len(in order) {
        let index = order[i];
        let key = string_to_bytes(in scan.counts.entries[index].key);
        append(inout out, in key, 0, bytes_len(in key));
        bytes_push(inout out, 9);
        let mut digits = [0u8; 20];
        let mut used = 0usize;
        let mut value = scan.counts.entries[index].value;
        while value > 0 {
            digits[used] = cast<u8>(value % 10) + 48;
            used += 1;
            value /= 10;
        }
        while used > 0 {
            used -= 1;
            bytes_push(inout out, digits[used]);
        }
        bytes_push(inout out, 10);
    }
    return true;
}

fn http_frames(in data: Bytes, inout out: Bytes) -> bool {
    let size = bytes_len(in data);
    let mut at = 0usize;
    while at < size {
        if size - at < 2 { return false; }
        let length = cast<usize>(bytes_get(in data, at)) +
            256 * cast<usize>(bytes_get(in data, at + 1));
        at += 2;
        if length > size - at { return false; }
        if length > 8192 {
            bytes_push(inout out, 76);
        } else {
            let mut request = http::new();
            for i in 0..length { bytes_set(inout request.data, i, bytes_get(in data, at + i)); }
            if http::consume(inout request, length) == http::Parse::Ready {
                let mut status = 79u8;
                if request.is_get { status = 71; }
                bytes_push(inout out, status);
                bytes_push(inout out, 9);
                append(inout out, in request.data, request.target_start, request.target_end);
            } else {
                bytes_push(inout out, 73);
            }
        }
        bytes_push(inout out, 10);
        at += length;
    }
    return true;
}

fn stream.step(inout s: State, dt: f64) -> void {
    s.output = bytes_new();
    if s.operation == 0 {
        s.valid = words(in s.input, inout s.output);
    } else {
        s.valid = http_frames(in s.input, inout s.output);
    }
}
