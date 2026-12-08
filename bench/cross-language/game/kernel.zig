const std = @import("std");
extern "c" fn calloc(n: usize, size: usize) ?*anyopaque;
extern "c" fn malloc(size: usize) ?*anyopaque;
extern "c" fn free(p: ?*anyopaque) void;
const Result = extern struct { nodes: u64, best: i32, scores: [7]i32, visits: [7]u32, points: [7]u32, grid: ?[*]u32, grid_len: usize };
const Board = struct { cur: u64 = 0, opp: u64 = 0, mask: u64 = 0 };
const Node = struct { b: Board = .{}, parent: usize = 0, child: [7]usize = .{ 0, 0, 0, 0, 0, 0, 0 }, visits: u32 = 0, points: u32 = 0, depth: u32 = 0, terminal: u32 = 0 };
fn move(mask: u64, c: usize) u64 {
    const s: u6 = @intCast(c * 7);
    return (mask + (@as(u64, 1) << s)) & (@as(u64, 63) << s);
}
fn won(b: u64) bool {
    for ([_]u6{ 1, 7, 6, 8 }) |s| {
        const m = b & (b >> s);
        if (m & (m >> @as(u6, @intCast(@as(u7, s) * 2))) != 0) return true;
    }
    return false;
}
fn play(b: Board, bit: u64) Board {
    return .{ .cur = b.opp, .opp = b.cur | bit, .mask = b.mask | bit };
}
fn initial(f: usize) Board {
    const a = [_]usize{ 3, 2, 3, 2, 4, 1, 4, 1 };
    const b = [_]usize{ 3, 3, 2, 4, 2, 4 };
    var p = Board{};
    const pos: []const usize = if (f == 0) &a else &b;
    for (pos) |c| p = play(p, move(p.mask, c));
    return p;
}
fn search(b: Board, d: u32, alpha_in: i32, beta: i32, nodes: *u64) i32 {
    nodes.* += 1;
    if (d == 0) return 0;
    var alpha = alpha_in;
    var best: i32 = -9999;
    var c: usize = 0;
    while (c < 7) : (c += 1) {
        const bit = move(b.mask, c);
        if (bit == 0) continue;
        const v = if (won(b.cur | bit)) 100 + @as(i32, @intCast(d)) else -search(play(b, bit), d - 1, -beta, -alpha, nodes);
        best = @max(best, v);
        alpha = @max(alpha, v);
        if (alpha >= beta) break;
    }
    return if (best == -9999) 0 else best;
}
fn alphabeta(depth: u32, fixture: usize, out: *Result) void {
    const b = initial(fixture);
    out.nodes = 1;
    var best: i32 = -10000;
    for (0..7) |c| {
        const bit = move(b.mask, c);
        const v: i32 = if (bit == 0) -9999 else if (won(b.cur | bit)) 100 + @as(i32, @intCast(depth)) else -search(play(b, bit), depth - 1, -10000, 10000, &out.nodes);
        out.scores[c] = v;
        if (v > best) {
            best = v;
            out.best = @intCast(c);
        }
    }
}
fn next(seed: *u32) u32 {
    seed.* = seed.* *% 1664525 +% 1013904223;
    return seed.*;
}
fn hasMove(mask: u64) bool {
    for (0..7) |c| if (move(mask, c) != 0) return true;
    return false;
}
fn mcts(iterations: u32, fixture: usize, out: *Result) c_int {
    const mem = calloc(@as(usize, iterations) + 1, @sizeOf(Node)) orelse return 1;
    const tree: [*]Node = @ptrCast(@alignCast(mem));
    defer free(mem);
    tree[0] = Node{ .b = initial(fixture) };
    var len: usize = 1;
    var seed: u32 = 0x12345678;
    var iter: u32 = 0;
    while (iter < iterations) : (iter += 1) {
        var idx: usize = 0;
        while (tree[idx].terminal == 0) {
            var expanded = false;
            for (0..7) |col| {
                const n = tree[idx];
                const bit = move(n.b.mask, col);
                if (bit != 0 and n.child[col] == 0) {
                    const b = play(n.b, bit);
                    const terminal: u32 = if (won(n.b.cur | bit)) (if (n.depth % 2 != 0) 1 else 3) else if (!hasMove(b.mask)) 2 else 0;
                    const child = len;
                    len += 1;
                    tree[idx].child[col] = child;
                    tree[child] = Node{ .b = b, .parent = idx, .depth = n.depth + 1, .terminal = terminal };
                    idx = child;
                    expanded = true;
                    break;
                }
            }
            if (expanded) break;
            const n = tree[idx];
            var best: u64 = 0;
            var chosen: usize = 0;
            for (0..7) |col| {
                const child = n.child[col];
                if (child == 0) continue;
                const x = tree[child];
                const gain: u32 = if (n.depth % 2 != 0) 2 * x.visits - x.points else x.points;
                const v = @as(u64, gain) * 1000000 / x.visits + @as(u64, n.visits) * 1000000 / x.visits;
                if (chosen == 0 or v > best) {
                    best = v;
                    chosen = child;
                }
            }
            idx = chosen;
        }
        var points: u32 = 0;
        if (tree[idx].terminal != 0) {
            points = tree[idx].terminal - 1;
        } else {
            var b = tree[idx].b;
            var depth = tree[idx].depth;
            while (true) {
                var count: u32 = 0;
                for (0..7) |c| {
                    if (move(b.mask, c) != 0) count += 1;
                }
                if (count == 0) {
                    points = 1;
                    break;
                }
                var selected = next(&seed) % count;
                var bit: u64 = 0;
                for (0..7) |c| {
                    bit = move(b.mask, c);
                    if (bit != 0) {
                        if (selected == 0) break;
                        selected -= 1;
                    }
                }
                if (won(b.cur | bit)) {
                    points = if (depth % 2 != 0) 0 else 2;
                    break;
                }
                b = play(b, bit);
                depth += 1;
            }
        }
        while (true) {
            tree[idx].visits += 1;
            tree[idx].points += points;
            if (idx == 0) break;
            idx = tree[idx].parent;
        }
    }
    out.nodes = @intCast(len);
    var best: u32 = 0;
    for (0..7) |c| {
        const child = tree[0].child[c];
        if (child != 0) {
            out.visits[c] = tree[child].visits;
            out.points[c] = tree[child].points;
        }
        if (out.visits[c] > best) {
            best = out.visits[c];
            out.best = @intCast(c);
        }
    }
    return 0;
}
fn life(gens: u32, size: usize, out: *Result) c_int {
    const stride = size / 32;
    const len = stride * size;
    const amem = malloc(len * @sizeOf(u32)) orelse return 1;
    const bmem = calloc(len, @sizeOf(u32)) orelse {
        free(amem);
        return 1;
    };
    var a: [*]u32 = @ptrCast(@alignCast(amem));
    var b: [*]u32 = @ptrCast(@alignCast(bmem));
    var seed: u32 = 0x12345678;
    for (0..len) |i| a[i] = next(&seed);
    var gen: u32 = 0;
    while (gen < gens) : (gen += 1) {
        for (0..size) |y| {
            for (0..stride) |x| {
                const i = y * stride + x;
                const above: u32 = if (y > 0) a[i - stride] else 0;
                const center = a[i];
                const below: u32 = if (y + 1 < size) a[i + stride] else 0;
                var masks = [_]u32{ above << 1, above, above >> 1, center << 1, center >> 1, below << 1, below, below >> 1 };
                if (y > 0 and x > 0) masks[0] |= a[i - stride - 1] >> 31;
                if (y > 0 and x + 1 < stride) masks[2] |= a[i - stride + 1] << 31;
                if (x > 0) masks[3] |= a[i - 1] >> 31;
                if (x + 1 < stride) masks[4] |= a[i + 1] << 31;
                if (y + 1 < size and x > 0) masks[5] |= a[i + stride - 1] >> 31;
                if (y + 1 < size and x + 1 < stride) masks[7] |= a[i + stride + 1] << 31;
                var ones: u32 = 0;
                var twos: u32 = 0;
                var fours: u32 = 0;
                var eights: u32 = 0;
                for (masks) |word| {
                    const c1 = ones & word;
                    ones ^= word;
                    const c2 = twos & c1;
                    twos ^= c1;
                    const c3 = fours & c2;
                    fours ^= c2;
                    eights ^= c3;
                }
                b[i] = twos & ~fours & ~eights & (ones | center);
            }
        }
        const tmp = a;
        a = b;
        b = tmp;
    }
    free(@ptrCast(b));
    out.grid = a;
    out.grid_len = len;
    return 0;
}
export fn run_kernel(mode: u32, amount: u32, parameter: u32, out: *Result) c_int {
    if (mode == 0) {
        alphabeta(amount, parameter, out);
        return 0;
    }
    if (mode == 1) return mcts(amount, parameter, out);
    return life(amount, parameter, out);
}
export fn free_grid(grid: ?[*]u32, len: usize) void {
    _ = len;
    if (grid) |p| free(@ptrCast(p));
}
