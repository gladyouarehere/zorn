/// Steady-state workload `arrays`: indexed reads and writes of a 4096-element array in the
/// state, half of the reads at a data-dependent index, so the bounds checks stay. The array
/// evolves from step to step; the validated result is the checksum after exactly 3 steps.
struct S {
    a: [u64; 4096],
    passes: u64,
    checksum: u64,
    steps: u64,
}

cell arrays {
    state: S;
    caps: [];
}

fn arrays.init() -> S {
    let mut a: [u64; 4096] = [0u64; 4096];
    for i in 0usize..4096usize {
        a[i] = cast<u64>(i) * 7 + 1;
    }
    return S { a: a, passes: 48, checksum: 0, steps: 0 };
}

fn arrays.step(inout s: S, _dt: f64) -> void {
    for p in 0u64..s.passes {
        for i in 1usize..4096usize {
            let j: usize = cast<usize>(s.a[i - 1] & 4095);
            s.a[i] = s.a[i] + s.a[j] + p & 0xffffffff;
        }
    }
    let mut acc: u64 = 0;
    for i in 0usize..4096usize {
        acc = acc + s.a[i];
    }
    s.checksum = acc;
    s.steps = s.steps + 1;
}
