import textmap;

// The host supplies size = operation * 1_000_000 + key count after init.
struct State {
    size: u32,
    stage: u32,
    result: u32,
    checksum: u64,
    keys: Seq<String>,
    ranks: Seq<usize>,
    map: textmap::Map,
}

cell hashmap { state: State; caps: []; }

fn hashmap.init() -> State {
    return State { size: 0, stage: 0, result: 0, checksum: 0,
        keys: seq_new(), ranks: seq_new(), map: textmap::new() };
}

fn key(number: u32) -> String {
    let mut text = string_new();
    for i in 0u32..8u32 {
        let digit = (number >> ((7 - i) * 4)) & 15;
        let mut ch = digit + 48;
        if digit >= 10 { ch = digit + 87; }
        string_push_char(inout text, ch);
    }
    return move text;
}

fn key_hash(in text: String) -> u32 {
    let mut h = 2166136261u32;
    for i in 0..string_len(in text) {
        h = wrapping_mul(h ^ cast<u32>(string_byte(in text, i)), 16777619u32);
    }
    return h;
}

fn fingerprint(in map: textmap::Map) -> u32 {
    let mut sum = 0u32;
    for i in 0..textmap::len(in map) {
        let item = key_hash(in map.entries[i].key) ^ truncate<u32>(map.entries[i].value);
        sum = wrapping_add(sum, item);
    }
    return sum;
}

fn add(inout s: State, i: usize, value: u64) -> bool {
    let copy = string_slice(in s.keys[i], 0, string_len(in s.keys[i]));
    return textmap::insert(inout s.map, textmap::Entry { key: move copy, value: value });
}

fn setup(inout s: State, n: usize, operation: u32) -> void {
    for i in 0..n * 2 {
        seq_push(inout s.keys, key(cast<u32>(i)));
    }
    let mut bands = 0u32;
    let mut bound = 1usize;
    while bound <= n {
        bands += 1;
        bound *= 2;
    }
    let mut random = 1u32;
    for _i in 0..(n + 1) / 2 {
        random = wrapping_add(wrapping_mul(random, 1664525u32), 1013904223u32);
        let band = (random >> 8) % bands;
        random = wrapping_add(wrapping_mul(random, 1664525u32), 1013904223u32);
        let width = 1usize << band;
        let rank = (width - 1 + cast<usize>(random >> 8) % width) % n;
        seq_push(inout s.ranks, rank);
    }
    if operation != 0 {
        for i in 0..n { assert add(inout s, i, cast<u64>(i) + 1); }
    }
}

fn run(inout s: State, n: usize, operation: u32) -> void {
    let mut result = 0u32;
    if operation == 0 {
        for i in 0..n {
            assert add(inout s, i, cast<u64>(i) + 1);
            result = wrapping_add(result, 1);
        }
    } else if operation == 1 {
        for i in 0..n {
            let pos = unwrap(textmap::index(in s.map, in s.keys[i]));
            result = wrapping_add(result, truncate<u32>(s.map.entries[pos].value));
        }
    } else if operation == 2 {
        for i in 0..n {
            if is_none(textmap::index(in s.map, in s.keys[n + i])) {
                result = wrapping_add(result, 1);
            }
        }
    } else if operation == 3 {
        for i in 0..n {
            let rank = s.ranks[i / 2];
            if i % 2 == 0 {
                let pos = unwrap(textmap::index(in s.map, in s.keys[rank]));
                result = wrapping_add(result, truncate<u32>(s.map.entries[pos].value));
            } else if is_none(textmap::index(in s.map, in s.keys[n + rank])) {
                result = wrapping_add(result, 1);
            }
        }
    } else if operation == 4 {
        for i in 0..n {
            let pos = unwrap(textmap::index(in s.map, in s.keys[i]));
            s.map.entries[pos].value += 1;
            result = wrapping_add(result, truncate<u32>(s.map.entries[pos].value));
        }
    } else if operation == 5 {
        for i in 0..n {
            assert textmap::remove(inout s.map, in s.keys[i]);
            assert add(inout s, i, cast<u64>(i) + 2);
            result = wrapping_add(result, 1);
        }
    } else if operation == 6 {
        for i in 0..n {
            if textmap::remove(inout s.map, in s.keys[i]) {
                result = wrapping_add(result, 1);
            }
        }
    } else {
        result = fingerprint(in s.map);
    }
    s.result = result;
}

fn hashmap.step(inout s: State, dt: f64) -> void {
    let operation = s.size / 1000000;
    let n = cast<usize>(s.size % 1000000);
    assert n > 0 && operation <= 7;
    if s.stage == 0 {
        setup(inout s, n, operation);
    } else if s.stage == 1 {
        run(inout s, n, operation);
    } else {
        if operation == 6 { assert textmap::len(in s.map) == 0; }
        else { assert textmap::len(in s.map) == n; }
        s.checksum = (cast<u64>(fingerprint(in s.map)) << 32) | cast<u64>(s.result);
    }
    s.stage += 1;
}
