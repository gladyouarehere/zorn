// Matched single-threaded Benchmarks Game kernels; float contraction is disabled.
export fn fannkuch(size: u32) u64 {
    const n: usize = size;
    var perm: [12]usize = @splat(0);
    var work: [12]usize = @splat(0);
    var count: [12]usize = @splat(0);
    for (0..n) |i| perm[i] = i;
    var r: usize = n;
    var maximum: u64 = 0;
    var sum: i64 = 0;
    var positive = true;
    while (true) {
        while (r > 1) { count[r - 1] = r; r -= 1; }
        @memcpy(work[0..n], perm[0..n]);
        var flips: u64 = 0;
        while (work[0] != 0) {
            var l: usize = 0;
            var h: usize = work[0];
            while (l < h) : ({ l += 1; h -= 1; }) {
                const t = work[l]; work[l] = work[h]; work[h] = t;
            }
            flips += 1;
        }
        maximum = @max(maximum, flips);
        if (positive) { sum += @intCast(flips); } else { sum -= @as(i64, @intCast(flips)); }
        while (true) {
            if (r == n) return @as(u64, @intCast(sum + 1)) * 128 + maximum;
            const first = perm[0];
            for (0..r) |i| perm[i] = perm[i + 1];
            perm[r] = first;
            count[r] -= 1;
            if (count[r] != 0) break;
            r += 1;
        }
        positive = !positive;
    }
}

fn product(src: *const [5500]f64, dst: *[5500]f64, n: usize, transpose: bool) void {
    @setFloatMode(.strict);
    for (0..n) |i| {
        var sum: f64 = 0.0;
        for (0..n) |j| {
            const k = i + j;
            const d = k * (k + 1) / 2 + (if (transpose) j else i) + 1;
            sum += src[j] / @as(f64, @floatFromInt(d));
        }
        dst[i] = sum;
    }
}

export fn spectral_norm(size: u32) u64 {
    @setFloatMode(.strict);
    const n: usize = size;
    var u: [5500]f64 = @splat(0.0);
    var v: [5500]f64 = @splat(0.0);
    var tmp: [5500]f64 = @splat(0.0);
    for (0..n) |i| u[i] = 1.0;
    for (0..10) |_| {
        product(&u, &tmp, n, false);
        product(&tmp, &v, n, true);
        product(&v, &tmp, n, false);
        product(&tmp, &u, n, true);
    }
    var uv: f64 = 0.0;
    var vv: f64 = 0.0;
    for (0..n) |i| { uv += u[i] * v[i]; vv += v[i] * v[i]; }
    return @intFromFloat(@sqrt(uv / vv) * 1_000_000_000.0 + 0.5);
}
