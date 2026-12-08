// Single-threaded Benchmarks Game fannkuch-redux. The host writes size at runtime.
struct FannkuchState {
    size: u32,
    checksum: u64,
}

cell fannkuch {
    state: FannkuchState;
    caps: [];
    invariant: state.size >= 1 && state.size <= 12;
}

fn fannkuch.init() -> FannkuchState {
    return FannkuchState { size: 10, checksum: 0 };
}

fn fannkuch.step(inout s: FannkuchState, _dt: f64) -> void {
    let n = cast<usize>(s.size);
    let mut perm: [usize; 12] = [0; _];
    let mut work: [usize; 12] = [0; _];
    let mut count: [usize; 12] = [0; _];
    for i in 0usize..n { perm[i] = i; }
    let mut r = n;
    let mut sum: i64 = 0;
    let mut max_flips: u64 = 0;
    let mut positive = true;
    let mut done = false;
    while !done {
        while r > 1 {
            count[r - 1] = r;
            r -= 1;
        }
        for i in 0usize..n { work[i] = perm[i]; }
        let mut flips: u64 = 0;
        while work[0] != 0 {
            let mut left: usize = 0;
            let mut right = work[0];
            while left < right {
                let a = work[left];
                work[left] = work[right];
                work[right] = a;
                left += 1;
                right -= 1;
            }
            flips += 1;
        }
        if flips > max_flips { max_flips = flips; }
        if positive { sum += cast<i64>(flips); } else { sum -= cast<i64>(flips); }
        let mut next = false;
        while !next && !done {
            if r == n {
                done = true;
            } else {
                let first = perm[0];
                for i in 0usize..r { perm[i] = perm[i + 1]; }
                perm[r] = first;
                count[r] -= 1;
                if count[r] > 0 { next = true; } else { r += 1; }
            }
        }
        positive = !positive;
    }
    // The minimum checksum for the supported sizes is -1; max flips is < 128.
    s.checksum = cast<u64>(sum + 1) * 128 + max_flips;
}
