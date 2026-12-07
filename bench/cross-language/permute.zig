// Port of Are We Fast Yet's Permute benchmark (see AWFY-LICENSE.md).
const std = @import("std");

const capacity = 11;

const Permuter = struct {
    count: i32,
    v: [capacity]i32,
};

fn swapElements(p: *Permuter, i: usize, j: usize) void {
    const tmp = p.v[i];
    p.v[i] = p.v[j];
    p.v[j] = tmp;
}

fn permutePrefix(p: *Permuter, n: usize) void {
    p.count += 1;
    if (n != 0) {
        const n1 = n - 1;
        permutePrefix(p, n1);
        // AWFY visits i = n1, n1 - 1, ..., 0.
        var i = n;
        while (i > 0) {
            i -= 1;
            swapElements(p, n1, i);
            permutePrefix(p, n1);
            swapElements(p, n1, i);
        }
    }
}

export fn awfy_kernel(size: u32) u64 {
    const n: usize = size;
    var p = Permuter{ .count = 0, .v = @splat(0) };
    // Distinct elements make every swap move data; AWFY's zero-filled array cannot show one.
    for (p.v[0..n], 0..) |*value, i| value.* = @intCast(i);
    // Keep the initial array, every swap, and the restored array observable at the boundary.
    std.mem.doNotOptimizeAway(&p);
    permutePrefix(&p, n);
    std.mem.doNotOptimizeAway(&p);
    for (p.v[0..n], 0..) |value, i| {
        if (value != @as(i32, @intCast(i))) return 0;
    }
    return @intCast(p.count);
}

test "permute counts" {
    try std.testing.expectEqual(@as(u64, 3), awfy_kernel(1));
    try std.testing.expectEqual(@as(u64, 10), awfy_kernel(2));
    try std.testing.expectEqual(@as(u64, 1237), awfy_kernel(5));
    try std.testing.expectEqual(@as(u64, 8660), awfy_kernel(6));
    try std.testing.expectEqual(@as(u64, 69281), awfy_kernel(7));
}
