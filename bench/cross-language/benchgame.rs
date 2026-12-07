// Matched single-threaded Benchmarks Game kernels.
#[unsafe(no_mangle)]
pub extern "C" fn fannkuch(n: u32) -> u64 {
    let n = n as usize;
    let mut perm = [0usize; 12];
    let mut work = [0usize; 12];
    let mut count = [0usize; 12];
    for (i, p) in perm.iter_mut().enumerate().take(n) { *p = i; }
    let (mut r, mut maximum, mut sum, mut positive) = (n, 0u64, 0i64, true);
    loop {
        while r > 1 { count[r - 1] = r; r -= 1; }
        work[..n].copy_from_slice(&perm[..n]);
        let mut flips = 0u64;
        while work[0] != 0 {
            let end = work[0];
            work[..=end].reverse();
            flips += 1;
        }
        maximum = maximum.max(flips);
        if positive { sum += flips as i64; } else { sum -= flips as i64; }
        loop {
            if r == n { return (sum + 1) as u64 * 128 + maximum; }
            perm[..=r].rotate_left(1);
            count[r] -= 1;
            if count[r] != 0 { break; }
            r += 1;
        }
        positive = !positive;
    }
}

fn product(src: &[f64; 5500], dst: &mut [f64; 5500], n: usize, transpose: bool) {
    for i in 0..n {
        let mut sum = 0.0;
        for j in 0..n {
            let k = i + j;
            let d = k * (k + 1) / 2 + if transpose { j } else { i } + 1;
            sum += src[j] / d as f64;
        }
        dst[i] = sum;
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn spectral_norm(n: u32) -> u64 {
    let n = n as usize;
    let mut u = [0.0; 5500];
    let mut v = [0.0; 5500];
    let mut tmp = [0.0; 5500];
    u[..n].fill(1.0);
    for _ in 0..10 {
        product(&u, &mut tmp, n, false);
        product(&tmp, &mut v, n, true);
        product(&v, &mut tmp, n, false);
        product(&tmp, &mut u, n, true);
    }
    let (mut uv, mut vv) = (0.0, 0.0);
    for i in 0..n { uv += u[i] * v[i]; vv += v[i] * v[i]; }
    ((uv / vv).sqrt() * 1_000_000_000.0 + 0.5) as u64
}
