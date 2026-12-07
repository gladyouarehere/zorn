// Sorting/search benchmark. The host calls step for setup, kernel, then verification.
// Config: low 20 bits = size, then one type bit, two distribution bits, algorithm.
struct State {
    size: u32,
    phase: u32,
    kind: u32,
    distribution: u32,
    algorithm: u32,
    numbers: Seq<i64>,
    number_buffer: Seq<i64>,
    texts: Seq<String>,
    text_buffer: Seq<String>,
    answers: Seq<usize>,
    sentinel: String,
    expected_xor: u32,
    expected_sum: u32,
    checksum: u64,
}

cell sorting {
    state: State;
    caps: [];
}

fn sorting.init() -> State {
    return State {
        size: 0, phase: 0, kind: 0, distribution: 0, algorithm: 0,
        numbers: seq_new(), number_buffer: seq_new(), texts: seq_new(),
        text_buffer: seq_new(), answers: seq_new(), sentinel: string_from("~~~~~~~~~~"),
        expected_xor: 0, expected_sum: 0, checksum: 0,
    };
}

fn text_for(v: i64) -> String {
    let mut value = cast<u64>(v + 2147483648i64);
    let mut factor = 1000000000u64;
    let mut text = string_new();
    for i in 0usize..10usize {
        let digit = value / factor;
        value = value % factor;
        string_push_char(inout text, cast<u32>(digit) + 48u32);
        if factor > 1 { factor = factor / 10u64; }
    }
    return move text;
}

fn number_hash(value: i64) -> u32 {
    let u = cast<u32>(value + 2147483648i64);
    let mut h = 2166136261u32;
    for i in 0u32..4u32 {
        h = wrapping_mul(h ^ ((u >> (i * 8u32)) & 255u32), 16777619u32);
    }
    return h;
}

fn text_hash(in text: String) -> u32 {
    let mut h = 2166136261u32;
    for i in 0usize..string_len(in text) {
        h = wrapping_mul(h ^ cast<u32>(string_byte(in text, i)), 16777619u32);
    }
    return h;
}

fn compare(in s: State, a: usize, b: usize) -> i32 {
    if s.kind == 0 {
        if s.numbers[a] < s.numbers[b] { return -1; }
        if s.numbers[a] > s.numbers[b] { return 1; }
        return 0;
    }
    return string_cmp(in s.texts[a], in s.texts[b]);
}

fn compare_pivot(in s: State, a: usize, number: i64, in text: String) -> i32 {
    if s.kind == 0 {
        if s.numbers[a] < number { return -1; }
        if s.numbers[a] > number { return 1; }
        return 0;
    }
    return string_cmp(in s.texts[a], in text);
}

fn exchange(inout s: State, a: usize, b: usize) -> void {
    if a == b { return; }
    if s.kind == 0 {
        let tmp = s.numbers[a];
        s.numbers[a] = s.numbers[b];
        s.numbers[b] = tmp;
    } else {
        let mut tmp = string_new();
        swap(inout s.texts[a], inout tmp);
        swap(inout s.texts[b], inout tmp);
        swap(inout s.texts[a], inout tmp);
    }
}

fn to_buffer(inout s: State, source: usize, destination: usize) -> void {
    if s.kind == 0 {
        s.number_buffer[destination] = s.numbers[source];
    } else {
        swap(inout s.texts[source], inout s.text_buffer[destination]);
    }
}

fn buffers_swap(inout s: State) -> void {
    if s.kind == 0 {
        swap(inout s.numbers, inout s.number_buffer);
    } else {
        swap(inout s.texts, inout s.text_buffer);
    }
}

// Three-way partition, midpoint pivot; equal keys never degenerate to quadratic work.
fn quick(inout s: State, lo: usize, hi: usize) -> void {
    if hi - lo < 2 { return; }
    let middle = lo + (hi - lo) / 2;
    let mut pivot_number = 0i64;
    let mut pivot_text = string_new();
    if s.kind == 0 {
        pivot_number = s.numbers[middle];
    } else {
        pivot_text = string_slice(in s.texts[middle], 0, string_len(in s.texts[middle]));
    }
    let mut lt = lo;
    let mut i = lo;
    let mut gt = hi;
    while i < gt {
        let order = compare_pivot(in s, i, pivot_number, in pivot_text);
        if order < 0 {
            exchange(inout s, lt, i);
            lt += 1;
            i += 1;
        } else {
            if order > 0 {
                gt -= 1;
                exchange(inout s, i, gt);
            } else {
                i += 1;
            }
        }
    }
    quick(inout s, lo, lt);
    quick(inout s, gt, hi);
}

fn merge_sort(inout s: State, n: usize) -> void {
    let mut width = 1usize;
    while width < n {
        let mut start = 0usize;
        while start < n {
            let mut middle = start + width;
            if middle > n { middle = n; }
            let mut end = middle + width;
            if end > n { end = n; }
            let mut left = start;
            let mut right = middle;
            let mut out = start;
            while left < middle && right < end {
                if compare(in s, left, right) <= 0 {
                    to_buffer(inout s, left, out);
                    left += 1;
                } else {
                    to_buffer(inout s, right, out);
                    right += 1;
                }
                out += 1;
            }
            while left < middle { to_buffer(inout s, left, out); left += 1; out += 1; }
            while right < end { to_buffer(inout s, right, out); right += 1; out += 1; }
            start = end;
        }
        buffers_swap(inout s);
        width *= 2;
    }
}

fn sift(inout s: State, first: usize, end: usize) -> void {
    let mut root = first;
    while root * 2 + 1 < end {
        let mut child = root * 2 + 1;
        if child + 1 < end && compare(in s, child, child + 1) < 0 { child += 1; }
        if compare(in s, root, child) >= 0 { return; }
        exchange(inout s, root, child);
        root = child;
    }
}

fn heap_sort(inout s: State, n: usize) -> void {
    let mut start = n / 2;
    while start > 0 {
        start -= 1;
        sift(inout s, start, n);
    }
    let mut end = n;
    while end > 1 {
        end -= 1;
        exchange(inout s, 0, end);
        sift(inout s, 0, end);
    }
}

fn digit(in s: State, index: usize, pass: usize) -> usize {
    if s.kind == 0 {
        let key = cast<u32>(s.numbers[index] + 2147483648i64);
        return cast<usize>((key >> cast<u32>(pass * 8)) & 255u32);
    }
    return cast<usize>(string_byte(in s.texts[index], 9 - pass));
}

fn radix_sort(inout s: State, n: usize) -> void {
    let mut passes = 4usize;
    if s.kind != 0 { passes = 10; }
    for pass in 0usize..passes {
        let mut count: [usize; 256] = [0; 256];
        for i in 0usize..n { let d = digit(in s, i, pass); count[d] += 1; }
        let mut position = 0usize;
        for d in 0usize..256usize {
            let length = count[d];
            count[d] = position;
            position += length;
        }
        for i in 0usize..n {
            let d = digit(in s, i, pass);
            to_buffer(inout s, i, count[d]);
            count[d] += 1;
        }
        buffers_swap(inout s);
    }
}

// Lower-bound searches alternate existing keys and a key above the generated range.
fn searches(inout s: State, n: usize) -> void {
    for q in 0usize..n {
        let needle = (q * 7919) % n;
        let mut lo = 0usize;
        let mut hi = n;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let mut order = 0i32;
            if q % 2 == 0 {
                order = compare(in s, mid, needle);
            } else {
                order = compare_pivot(in s, mid, 2147483648i64, in s.sentinel);
            }
            if order < 0 { lo = mid + 1; } else { hi = mid; }
        }
        s.answers[q] = lo;
    }
}

fn prepare(inout s: State) -> void {
    let n = cast<usize>(s.size % 1048576u32);
    let config = s.size / 1048576u32;
    s.kind = config % 2u32;
    s.distribution = (config / 2u32) % 4u32;
    s.algorithm = config / 8u32;
    s.numbers = seq_new();
    s.number_buffer = seq_new();
    s.texts = seq_new();
    s.text_buffer = seq_new();
    s.answers = seq_new();
    s.expected_xor = 0;
    s.expected_sum = 0;
    let mut seed = 305419896u32;
    for i in 0usize..n {
        seed = wrapping_add(wrapping_mul(seed, 1664525u32), 1013904223u32);
        let mut v = cast<i64>(seed) - 2147483648i64;
        if s.distribution == 1 {
            let mut j = i;
            if i % 100 == 0 && i + 1 < n { j += 1; }
            if i % 100 == 1 { j -= 1; }
            v = cast<i64>(j) - cast<i64>(n / 2);
        } else {
            if s.distribution == 2 { v = cast<i64>(n - i) - cast<i64>(n / 2); }
            if s.distribution == 3 { v = cast<i64>(seed % 16u32) - 8i64; }
        }
        let mut h = 0u32;
        if s.kind == 0 {
            seq_push(inout s.numbers, v);
            seq_push(inout s.number_buffer, 0);
            h = number_hash(v);
        } else {
            let text = text_for(v);
            h = text_hash(in text);
            seq_push(inout s.texts, move text);
            seq_push(inout s.text_buffer, string_new());
        }
        s.expected_xor = s.expected_xor ^ h;
        s.expected_sum = wrapping_add(s.expected_sum, h);
        seq_push(inout s.answers, 0);
    }
    if s.algorithm == 4 { quick(inout s, 0, n); }
}

fn verify(inout s: State) -> void {
    let n = cast<usize>(s.size % 1048576u32);
    let mut actual_xor = 0u32;
    let mut actual_sum = 0u32;
    if s.kind == 0 { assert seq_len(in s.numbers) == n; }
    else { assert seq_len(in s.texts) == n; }
    for i in 0usize..n {
        if i > 0 { assert compare(in s, i - 1, i) <= 0; }
        let mut h = 0u32;
        if s.kind == 0 { h = number_hash(s.numbers[i]); }
        else { h = text_hash(in s.texts[i]); }
        actual_xor = actual_xor ^ h;
        actual_sum = wrapping_add(actual_sum, h);
        if s.algorithm == 4 {
            let answer = s.answers[i];
            if i % 2 == 0 {
                let needle = (i * 7919) % n;
                assert answer < n;
                assert compare(in s, answer, needle) == 0;
                if answer > 0 { assert compare(in s, answer - 1, needle) < 0; }
            } else { assert answer == n; }
        }
    }
    assert actual_xor == s.expected_xor;
    assert actual_sum == s.expected_sum;
    s.checksum = (cast<u64>(actual_xor) << 32u32) | cast<u64>(actual_sum);
}

fn sorting.step(inout s: State, dt: f64) -> void {
    if s.phase == 0 {
        prepare(inout s);
        s.phase = 1;
    } else {
        if s.phase == 1 {
            let n = cast<usize>(s.size % 1048576u32);
            if s.algorithm == 0 { quick(inout s, 0, n); }
            if s.algorithm == 1 { merge_sort(inout s, n); }
            if s.algorithm == 2 { heap_sort(inout s, n); }
            if s.algorithm == 3 { radix_sort(inout s, n); }
            if s.algorithm == 4 { searches(inout s, n); }
            s.phase = 2;
        } else {
            verify(inout s);
            s.phase = 0;
        }
    }
}
