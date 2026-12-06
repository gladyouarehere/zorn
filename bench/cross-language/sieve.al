// Port of Sieve from Are We Fast Yet.
struct S {
    checksum: u64,
    size: u32,
}

cell sieve {
    state: S;
    caps: [];
}

fn sieve.init() -> S {
    return S { checksum: 0, size: 5000 };
}

fn sieve.step(inout s: S, _dt: f64) -> void {
    let limit = cast<i32>(s.size);
    let mut flags: [bool; 5000] = [true; _];
    let mut prime_count: i32 = 0;
    for i in 2i32..limit + 1 {
        if flags[cast<usize>(i - 1)] {
            prime_count = prime_count + 1;
            let mut k: i32 = i + i;
            while k <= limit {
                flags[cast<usize>(k - 1)] = false;
                k = k + i;
            }
        }
    }
    s.checksum = cast<u64>(prime_count);
}
