/// Steady-state workload `calls`: deep and frequent calls of small functions. Every call runs
/// the function-entry stack check and safepoint poll. `fib` makes about 243 thousand shallow
/// calls per step, `depth` one chain 2000 frames deep. The result is the same after any number
/// of steps.
struct S {
    n: u64,
    d: u64,
    checksum: u64,
    steps: u64,
}

cell calls {
    state: S;
    caps: [];
}

fn fib(n: u64) -> u64 {
    if n < 2 {
        return n;
    }
    return fib(n - 1) + fib(n - 2);
}

fn depth(n: u64) -> u64 {
    if n == 0 {
        return 0;
    }
    return depth(n - 1) + 1;
}

fn calls.init() -> S {
    return S { n: 25, d: 2000, checksum: 0, steps: 0 };
}

fn calls.step(inout s: S, _dt: f64) -> void {
    s.checksum = fib(s.n) + depth(s.d);
    s.steps = s.steps + 1;
}
