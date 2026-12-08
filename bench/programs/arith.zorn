/// Steady-state workload `arith`: an integer-heavy inner loop of checked multiplications,
/// additions and shifts (an LCG folded into an accumulator). `step` recomputes the checksum
/// from `seed`, so the result is the same after any number of steps.
struct S {
    seed: u64,
    iters: u64,
    checksum: u64,
    steps: u64,
}

cell arith {
    state: S;
    caps: [];
}

fn arith.init() -> S {
    return S { seed: 12345, iters: 400000, checksum: 0, steps: 0 };
}

fn arith.step(inout s: S, _dt: f64) -> void {
    let mut x: u64 = s.seed;
    let mut acc: u64 = 0;
    for i in 0u64..s.iters {
        x = x * 2654435761 + i & 0xffffffff;
        acc = acc + (x >> 7) + (x << 3 & 0xffff);
    }
    s.checksum = acc;
    s.steps = s.steps + 1;
}
