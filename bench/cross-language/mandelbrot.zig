// Port of Are We Fast Yet's Mandelbrot kernel (see AWFY-LICENSE.md).
export fn awfy_kernel(size: u32) u64 {
    @setFloatMode(.strict);
    var sum: u64 = 0;
    var byte_acc: u32 = 0;
    var bit_num: u32 = 0;
    var y: u32 = 0;
    while (y < size) : (y += 1) {
        const ci = 2.0 * @as(f64, @floatFromInt(y)) / @as(f64, @floatFromInt(size)) - 1.0;
        var x: u32 = 0;
        while (x < size) : (x += 1) {
            var zrzr: f64 = 0.0;
            var zi: f64 = 0.0;
            var zizi: f64 = 0.0;
            const cr = 2.0 * @as(f64, @floatFromInt(x)) / @as(f64, @floatFromInt(size)) - 1.5;
            var z: u32 = 0;
            var not_done = true;
            var escape: u32 = 0;
            while (not_done and z < 50) : (z += 1) {
                const zr = zrzr - zizi + cr;
                zi = 2.0 * zr * zi + ci;
                zrzr = zr * zr;
                zizi = zi * zi;
                if (zrzr + zizi > 4.0) {
                    not_done = false;
                    escape = 1;
                }
            }
            byte_acc = (byte_acc << 1) + escape;
            bit_num += 1;
            if (bit_num == 8) {
                sum += byte_acc;
                byte_acc = 0;
                bit_num = 0;
            } else if (x == size - 1) {
                byte_acc <<= @intCast(8 - bit_num);
                sum += byte_acc;
                byte_acc = 0;
                bit_num = 0;
            }
        }
    }
    return sum;
}

test "mandelbrot checksums and partial byte" {
    const testing = @import("std").testing;
    try testing.expectEqual(@as(u64, 0), awfy_kernel(0));
    try testing.expectEqual(@as(u64, 128), awfy_kernel(1));
    try testing.expectEqual(@as(u64, 232154), awfy_kernel(130));
}
