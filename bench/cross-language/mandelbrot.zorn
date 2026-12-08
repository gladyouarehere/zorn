// Port of Are We Fast Yet's Mandelbrot kernel.
struct MandelbrotState {
    checksum: u64,
    size: u32,
}

cell mandelbrot {
    state: MandelbrotState;
    caps: [];
}

fn mandelbrot.init() -> MandelbrotState {
    return MandelbrotState { checksum: 0, size: 130 };
}

fn mandelbrot.step(inout s: MandelbrotState, _dt: f64) -> void {
    let size = s.size;
    let mut sum: u64 = 0;
    let mut byte_acc: u32 = 0;
    let mut bit_num: u32 = 0;
    let mut y: u32 = 0;
    while y < size {
        let ci = 2.0 * cast<f64>(y) / cast<f64>(size) - 1.0;
        let mut x: u32 = 0;
        while x < size {
            let mut zrzr: f64 = 0.0;
            let mut zi: f64 = 0.0;
            let mut zizi: f64 = 0.0;
            let cr = 2.0 * cast<f64>(x) / cast<f64>(size) - 1.5;
            let mut z: u32 = 0;
            let mut not_done = true;
            let mut escape: u32 = 0;
            while not_done && z < 50 {
                let zr = zrzr - zizi + cr;
                zi = 2.0 * zr * zi + ci;
                zrzr = zr * zr;
                zizi = zi * zi;
                if zrzr + zizi > 4.0 {
                    not_done = false;
                    escape = 1;
                }
                z += 1;
            }
            byte_acc = (byte_acc << 1) + escape;
            bit_num += 1;
            if bit_num == 8 {
                sum += cast<u64>(byte_acc);
                byte_acc = 0;
                bit_num = 0;
            } else if x == size - 1 {
                byte_acc = byte_acc << 8 - bit_num;
                sum += cast<u64>(byte_acc);
                byte_acc = 0;
                bit_num = 0;
            }
            x += 1;
        }
        y += 1;
    }
    s.checksum = sum;
}
