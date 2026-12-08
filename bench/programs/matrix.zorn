/// Steady-state workload `matrix`: nested counted loops (a 64x64 f64 matrix product), so a
/// safepoint runs on every back-edge of the inner loop. `step` refills the inputs and computes
/// the product `reps` (3) times, so the result is the same after any number of steps.
struct S {
    a: [[f64; 64]; 64],
    b: [[f64; 64]; 64],
    c: [[f64; 64]; 64],
    reps: u64,
    checksum: f64,
    steps: u64,
}

cell matrix {
    state: S;
    caps: [];
}

fn matrix.init() -> S {
    let z: [[f64; 64]; 64] = [[0.0; 64]; 64];
    return S { a: z, b: z, c: z, reps: 3, checksum: 0.0, steps: 0 };
}

fn matrix.step(inout s: S, _dt: f64) -> void {
    for i in 0usize..64usize {
        for j in 0usize..64usize {
            s.a[i][j] = cast<f64>((i * 64 + j) % 7) * 0.5 - 1.0;
            s.b[i][j] = cast<f64>((i + 3 * j) % 11) * 0.25;
        }
    }
    let mut sum: f64 = 0.0;
    for _r in 0u64..s.reps {
        sum = 0.0;
        for i in 0usize..64usize {
            for j in 0usize..64usize {
                let mut acc: f64 = 0.0;
                for k in 0usize..64usize {
                    acc = acc + s.a[i][k] * s.b[k][j];
                }
                s.c[i][j] = acc;
                sum = sum + acc;
            }
        }
    }
    s.checksum = sum;
    s.steps = s.steps + 1;
}
