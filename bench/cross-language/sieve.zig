// Port of Sieve from Are We Fast Yet (see AWFY-LICENSE.md).
export fn awfy_kernel(_: u32) u64 {
    var flags: [5000]bool = undefined;
    @memset(&flags, true);
    var prime_count: i32 = 0;
    var i: i32 = 2;
    while (i <= 5000) : (i += 1) {
        if (flags[@intCast(i - 1)]) {
            prime_count += 1;
            var k = i + i;
            while (k <= 5000) : (k += i) {
                flags[@intCast(k - 1)] = false;
            }
        }
    }
    return @intCast(prime_count);
}

test "sieve checksum" {
    try @import("std").testing.expectEqual(@as(u64, 669), awfy_kernel(5000));
}
