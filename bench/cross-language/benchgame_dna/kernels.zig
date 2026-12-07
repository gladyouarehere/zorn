const std = @import("std");
const allocator = std.heap.c_allocator;
const Node = struct { left: ?*Node, right: ?*Node };
fn makeTree(depth: u32) *Node {
    const left = if (depth > 0) makeTree(depth - 1) else null;
    const right = if (depth > 0) makeTree(depth - 1) else null;
    const node = allocator.create(Node) catch @panic("out of memory");
    node.* = .{ .left = left, .right = right };
    return node;
}
fn check(node: *const Node) u64 {
    if (node.left) |left| return 1 + check(left) + check(node.right.?);
    return 1;
}
fn drop(node: *Node) void {
    if (node.left) |left| {
        drop(left);
        drop(node.right.?);
    }
    allocator.destroy(node);
}
export fn tree_new(depth: u32) *anyopaque {
    return @ptrCast(makeTree(depth));
}
export fn tree_check(root: *const anyopaque) u64 {
    return check(@ptrCast(@alignCast(root)));
}
export fn tree_drop(root: *anyopaque) void {
    drop(@ptrCast(@alignCast(root)));
}
export fn fasta(size: u32, t: [*]const u8, out: [*]u8) usize {
    const n: usize = size / 10;
    const lengths = [_]usize{ 2 * n, 3 * n, @as(usize, size) - 5 * n };
    const headers = [_]usize{ 543, 565, 590 };
    const header_lens = [_]usize{ 22, 25, 30 };
    var p: usize = 0;
    var seed: u32 = 42;
    const ip = [_]f64{ 0.27, 0.12, 0.12, 0.27, 0.02, 0.02, 0.02, 0.02, 0.02, 0.02, 0.02, 0.02, 0.02, 0.02, 0.02 };
    const hp = [_]f64{ 0.3029549426680, 0.1979883004921, 0.1975473066391, 0.3015094502008 };
    var iub: [15]f64 = undefined;
    var homo: [4]f64 = undefined;
    var sum: f64 = 0;
    for (0..15) |i| {
        sum += ip[i];
        iub[i] = sum;
    }
    sum = 0;
    for (0..4) |i| {
        sum += hp[i];
        homo[i] = sum;
    }
    for (0..3) |r| {
        @memcpy(out[p..][0..header_lens[r]], t[headers[r]..][0..header_lens[r]]);
        p += header_lens[r];
        for (0..lengths[r]) |i| {
            var base: u8 = undefined;
            if (r == 0) base = t[i % 287] else {
                seed = (seed * 3877 + 29573) % 139968;
                const random = @as(f64, @floatFromInt(seed)) / 139968.0;
                var index: usize = 0;
                if (r == 1) {
                    while (index < 14 and random >= iub[index]) : (index += 1) {}
                    base = "acgtBDHKMNRSVWY"[index];
                } else {
                    while (index < 3 and random >= homo[index]) : (index += 1) {}
                    base = "acgt"[index];
                }
            }
            out[p] = base;
            p += 1;
            if (i % 60 == 59) {
                out[p] = '\n';
                p += 1;
            }
        }
        if (lengths[r] % 60 != 0) {
            out[p] = '\n';
            p += 1;
        }
    }
    return p;
}
export fn revcomp(input: [*]const u8, len: usize, t: [*]const u8, out: [*]u8) usize {
    var pos: usize = 0;
    var p: usize = 0;
    while (pos < len) {
        if (input[pos] != '>') @panic("invalid FASTA");
        while (pos < len) {
            const c = input[pos];
            pos += 1;
            out[p] = c;
            p += 1;
            if (c == '\n') break;
        }
        const start = pos;
        while (pos < len and input[pos] != '>') : (pos += 1) {}
        var cursor = pos;
        var line: usize = 0;
        while (cursor > start) {
            cursor -= 1;
            const c = input[cursor];
            if (c != '\n' and c != '\r') {
                const other = t[287 + @as(usize, c)];
                if (other == 0) @panic("invalid base");
                out[p] = other;
                p += 1;
                line += 1;
                if (line == 60) {
                    out[p] = '\n';
                    p += 1;
                    line = 0;
                }
            }
        }
        if (line != 0) {
            out[p] = '\n';
            p += 1;
        }
    }
    return p;
}
