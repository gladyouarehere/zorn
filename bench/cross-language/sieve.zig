// Port of Sieve from Are We Fast Yet (see AWFY-LICENSE.md).
export fn awfy_kernel(size: u32, scratch: [*]bool) u64 {
    const flags = scratch[0..size];
    @memset(flags, true);
    var prime_count: i32 = 0;
    const limit: i32 = @intCast(size);
    var i: i32 = 2;
    while (i <= limit) : (i += 1) {
        if (flags[@intCast(i - 1)]) {
            prime_count += 1;
            var k = i + i;
            while (k <= limit) : (k += i) {
                flags[@intCast(k - 1)] = false;
            }
        }
    }
    return @intCast(prime_count);
}

test "sieve checksum" {
    var scratch: [5000]bool = undefined;
    try @import("std").testing.expectEqual(@as(u64, 0), awfy_kernel(1, &scratch));
    try @import("std").testing.expectEqual(@as(u64, 10), awfy_kernel(30, &scratch));
    try @import("std").testing.expectEqual(@as(u64, 669), awfy_kernel(5000, &scratch));
}
