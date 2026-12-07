// Dense numeric and software graphics kernels. The host supplies the arrays
// outside the timed activation; indexed accesses retain the language checks.
extern "C" fn al_sqrt_f64(x: f64) -> f64;
struct State {
    size: u32,
    mode: u32,
    a: Seq<f64>,
    b: Seq<f64>,
    c: Seq<f64>,
    pixels: Seq<u8>,
}
cell numeric { state: State; caps: []; }
fn numeric.init() -> State {
    return State { size: 0, mode: 0, a: seq_new(), b: seq_new(), c: seq_new(), pixels: seq_new() };
}
fn gemm(inout s: State, n: usize) -> void {
    for i in 0usize..n {
        for k in 0usize..n {
            let a = s.a[i * n + k];
            for j in 0usize..n {
                s.c[i * n + j] += a * s.b[k * n + j];
            }
        }
    }
}
fn fft(inout s: State, n: usize) -> void {
    let mut j = 0usize;
    for i in 1usize..n {
        let mut bit = n / 2usize;
        while j >= bit { j -= bit; bit /= 2usize; }
        j += bit;
        if i < j {
            let r = s.a[i]; s.a[i] = s.a[j]; s.a[j] = r;
            let im = s.b[i]; s.b[i] = s.b[j]; s.b[j] = im;
        }
    }
    let mut len = 2usize;
    let mut stage = 0usize;
    while len <= n {
        let wr0 = s.c[stage * 2usize];
        let wi0 = s.c[stage * 2usize + 1usize];
        let half = len / 2usize;
        let mut start = 0usize;
        while start < n {
            let mut wr = 1.0; let mut wi = 0.0;
            for k in 0usize..half {
                let left = start + k; let right = left + half;
                let tr = wr * s.a[right] - wi * s.b[right];
                let ti = wr * s.b[right] + wi * s.a[right];
                let ur = s.a[left]; let ui = s.b[left];
                s.a[left] = ur + tr; s.b[left] = ui + ti;
                s.a[right] = ur - tr; s.b[right] = ui - ti;
                let next_wr = wr * wr0 - wi * wi0;
                wi = wr * wi0 + wi * wr0;
                wr = next_wr;
            }
            start += len;
        }
        len *= 2usize; stage += 1usize;
    }
}
fn ray(inout s: State, n: usize) -> void {
    let nf = cast<f64>(n);
    for y in 0usize..n {
        let dy = (cast<f64>(2usize * y + 1usize) / nf - 1.0) + 0.07;
        for x in 0usize..n {
            let dx = (cast<f64>(2usize * x + 1usize) / nf - 1.0) - 0.12;
            let disc = 1.0 - dx * dx - dy * dy;
            let p = (y * n + x) * 4usize;
            if disc > 0.0 {
                let z = al_sqrt_f64(disc);
                let mut light = 0.3 * dx - 0.4 * dy + 0.8 * z;
                if light < 0.0 { light = 0.0; }
                let shade = 0.2 + 0.8 * light;
                s.pixels[p] = cast<u8>(220.0 * shade);
                s.pixels[p + 1usize] = cast<u8>(140.0 * shade);
                s.pixels[p + 2usize] = cast<u8>(80.0 * shade);
            } else {
                s.pixels[p] = 12; s.pixels[p + 1usize] = 18; s.pixels[p + 2usize] = 30;
            }
            s.pixels[p + 3usize] = 255;
        }
    }
}
fn edge(ax: i64, ay: i64, bx: i64, by: i64, px: i64, py: i64) -> i64 {
    return (px - ax) * (by - ay) - (py - ay) * (bx - ax);
}
fn raster(inout s: State, n: usize) -> void {
    for p in 0usize..(n * n) {
        s.pixels[4usize * p] = 12; s.pixels[4usize * p + 1usize] = 18;
        s.pixels[4usize * p + 2usize] = 30; s.pixels[4usize * p + 3usize] = 255;
    }
    for t in 0usize..16usize {
        let ax = cast<i64>((t * 113usize + 31usize) % n);
        let ay = cast<i64>((t * 71usize + 17usize) % n);
        let bx = cast<i64>((t * 53usize + n / 2usize) % n);
        let by = cast<i64>((t * 137usize + n / 3usize) % n);
        let cx = cast<i64>((t * 97usize + n / 4usize) % n);
        let cy = cast<i64>((t * 179usize + n / 2usize) % n);
        let mut minx = ax; let mut maxx = ax; let mut miny = ay; let mut maxy = ay;
        if bx < minx { minx = bx; } if cx < minx { minx = cx; }
        if bx > maxx { maxx = bx; } if cx > maxx { maxx = cx; }
        if by < miny { miny = by; } if cy < miny { miny = cy; }
        if by > maxy { maxy = by; } if cy > maxy { maxy = cy; }
        for y in cast<usize>(miny)..(cast<usize>(maxy) + 1usize) {
            for x in cast<usize>(minx)..(cast<usize>(maxx) + 1usize) {
                let px = cast<i64>(x); let py = cast<i64>(y);
                let e0 = edge(ax, ay, bx, by, px, py);
                let e1 = edge(bx, by, cx, cy, px, py);
                let e2 = edge(cx, cy, ax, ay, px, py);
                if (e0 >= 0 && e1 >= 0 && e2 >= 0) || (e0 <= 0 && e1 <= 0 && e2 <= 0) {
                    let p = (y * n + x) * 4usize;
                    s.pixels[p] = cast<u8>((t * 47usize + 53usize) % 256usize);
                    s.pixels[p + 1usize] = cast<u8>((t * 91usize + 37usize) % 256usize);
                    s.pixels[p + 2usize] = cast<u8>((t * 29usize + 131usize) % 256usize);
                }
            }
        }
    }
}
fn numeric.step(inout s: State, _dt: f64) -> void {
    let n = cast<usize>(s.size);
    if s.mode == 0 { gemm(inout s, n); }
    else if s.mode == 1 { fft(inout s, n); }
    else if s.mode == 2 { ray(inout s, n); }
    else { raster(inout s, n); }
}
