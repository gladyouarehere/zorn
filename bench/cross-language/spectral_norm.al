// Single-threaded Benchmarks Game spectral-norm. Inputs and vectors live in state.
extern "C" fn al_sqrt_f64(x: f64) -> f64;

struct SpectralState {
    size: u32,
    checksum: u64,
    u: [f64; 5500],
    v: [f64; 5500],
    tmp: [f64; 5500],
}

cell spectral_norm {
    state: SpectralState;
    caps: [];
    invariant: state.size >= 1 && state.size <= 5500;
}

fn product(in source: [f64; 5500], inout dest: [f64; 5500], n: usize, transpose: bool) -> void {
    for i in 0usize..n {
        let mut sum: f64 = 0.0;
        for j in 0usize..n {
            let k = i + j;
            let mut denominator = k * (k + 1) / 2 + i + 1;
            if transpose { denominator = k * (k + 1) / 2 + j + 1; }
            sum += source[j] / cast<f64>(denominator);
        }
        dest[i] = sum;
    }
}

fn spectral_norm.init() -> SpectralState {
    return SpectralState { size: 500, checksum: 0, u: [0.0; _], v: [0.0; _], tmp: [0.0; _] };
}

fn spectral_norm.step(inout s: SpectralState, _dt: f64) -> void {
    let n = cast<usize>(s.size);
    for i in 0usize..n { s.u[i] = 1.0; }
    for _iteration in 0usize..10usize {
        product(in s.u, inout s.tmp, n, false);
        product(in s.tmp, inout s.v, n, true);
        product(in s.v, inout s.tmp, n, false);
        product(in s.tmp, inout s.u, n, true);
    }
    let mut v_bv: f64 = 0.0;
    let mut vv: f64 = 0.0;
    for i in 0usize..n {
        v_bv += s.u[i] * s.v[i];
        vv += s.v[i] * s.v[i];
    }
    s.checksum = cast<u64>(al_sqrt_f64(v_bv / vv) * 1000000000.0 + 0.5);
}
