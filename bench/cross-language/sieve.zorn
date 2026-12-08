// Port of Sieve from Are We Fast Yet.
struct S {
    checksum: u64,
    size: u32,
    flags: [bool; 33554432],
}

cell sieve {
    state: S;
    caps: [];
    invariant: state.size > 0 && cast<usize>(state.size) <= state.flags.len;
}

fn sieve.init() -> S {
    return S { checksum: 0, size: 5000, flags: [false; _] };
}

fn sieve.step(inout s: S, _dt: f64) -> void {
    let limit = cast<i32>(s.size);
    for i in 0usize..cast<usize>(s.size) {
        s.flags[i] = true;
    }
    let mut prime_count: i32 = 0;
    for i in 2i32..limit + 1 {
        if s.flags[cast<usize>(i - 1)] {
            prime_count = prime_count + 1;
            let mut k: i32 = i + i;
            while k <= limit {
                s.flags[cast<usize>(k - 1)] = false;
                k = k + i;
            }
        }
    }
    s.checksum = cast<u64>(prime_count);
}
