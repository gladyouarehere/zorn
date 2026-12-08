// Columnar query benchmark: Zig kernel. See README.md for the contract.
// columnar_zig_main.c parses argv, times the calls and prints the JSON line.
// Buffers come from the C heap (calloc/realloc/free resolved by the launcher's libc).
extern fn calloc(n: usize, size: usize) ?*anyopaque;
extern fn realloc(p: ?*anyopaque, size: usize) ?*anyopaque;
extern fn free(p: ?*anyopaque) void;

const GROUPS: u32 = 65536;
const KEY_MULTIPLIER: u32 = 0x2545F491;
const HASH_MULTIPLIER: u32 = 0x9E3779B1;
const FNV_BASIS: u32 = 2166136261;
const FNV_PRIME: u32 = 16777619;

pub const Table = extern struct { n: u32, m: u32, cust: [*]u32, grp: [*]u32, quantity: [*]u32, price: [*]u32, discount: [*]u32, date: [*]u32, dkey: [*]u32, region: [*]u32 };
pub const Result = extern struct { count: u64, total: u64, digest: u32 };

fn zeroed(comptime T: type, n: usize) ?[*]T {
    const p = calloc(if (n == 0) 1 else n, @sizeOf(T)) orelse return null;
    return @ptrCast(@alignCast(p));
}

fn Vec(comptime T: type) type {
    return struct {
        data: [*]T = undefined,
        len: usize = 0,
        cap: usize = 0,
        fn push(v: *@This(), x: T) bool {
            if (v.len == v.cap) {
                const cap = if (v.cap == 0) 16 else v.cap * 2;
                const p = realloc(if (v.cap == 0) null else @ptrCast(v.data), cap * @sizeOf(T)) orelse return false;
                v.data = @ptrCast(@alignCast(p));
                v.cap = cap;
            }
            v.data[v.len] = x;
            v.len += 1;
            return true;
        }
        fn deinit(v: *@This()) void {
            if (v.cap != 0) free(@ptrCast(v.data));
        }
    };
}

fn next(x: *u32) u32 {
    x.* ^= x.* << 13;
    x.* ^= x.* >> 17;
    x.* ^= x.* << 5;
    return x.*;
}

fn fold(h: u32, v: u32) u32 {
    return (h ^ v) *% FNV_PRIME;
}

fn capacity(entries: u32) u32 {
    var cap: u32 = 1;
    while (cap < 2 * entries) cap *= 2;
    return cap;
}

fn slotOf(key: u32, bits: u32) u32 {
    return if (bits == 0) 0 else (key *% HASH_MULTIPLIER) >> @intCast(32 - bits);
}

fn revenue(t: *const Table, i: u32) u32 {
    return t.price[i] * (100 - t.discount[i]);
}

/// Allocates and fills the eight columns; returns false when out of memory.
export fn columnar_generate(t: *Table, n: u32) bool {
    const m = if (n / 8 != 0) n / 8 else 1;
    var cols: [8][*]u32 = undefined;
    for (&cols, 0..) |*col, k| col.* = zeroed(u32, if (k < 6) n else m) orelse return false;
    t.* = .{ .n = n, .m = m, .cust = cols[0], .grp = cols[1], .quantity = cols[2], .price = cols[3], .discount = cols[4], .date = cols[5], .dkey = cols[6], .region = cols[7] };
    var x: u32 = 2463534242;
    const domain = m + m / 4;
    var j: u32 = 0;
    while (j < m) : (j += 1) {
        t.dkey[j] = (j *% KEY_MULTIPLIER) & 0x7FFFFFFF;
        t.region[j] = next(&x) % 25;
    }
    var i: u32 = 0;
    while (i < n) : (i += 1) {
        t.cust[i] = ((next(&x) % domain) *% KEY_MULTIPLIER) & 0x7FFFFFFF;
        t.grp[i] = (next(&x) % GROUPS) * 7919 + 1;
        t.quantity[i] = next(&x) % 50 + 1;
        t.price[i] = next(&x) % 100000 + 100;
        t.discount[i] = next(&x) % 11;
        t.date[i] = next(&x) % 2557;
    }
    return true;
}

export fn columnar_release(t: *Table) void {
    for ([_][*]u32{ t.cust, t.grp, t.quantity, t.price, t.discount, t.date, t.dkey, t.region }) |col| free(@ptrCast(col));
}

fn filter(t: *const Table, r: *Result) bool {
    var sel: Vec(u32) = .{};
    defer sel.deinit();
    var i: u32 = 0;
    while (i < t.n) : (i += 1) {
        const date = t.date[i];
        const discount = t.discount[i];
        if (date >= 365 and date < 1460 and discount >= 2 and discount <= 8 and t.quantity[i] < 30)
            if (!sel.push(i)) return false;
    }
    r.* = .{ .count = sel.len, .total = 0, .digest = 0 };
    for (sel.data[0..sel.len]) |row| {
        const rev = revenue(t, row);
        r.total += rev;
        r.digest +%= fold(fold(FNV_BASIS, row), rev);
    }
    return true;
}

fn aggregate(t: *const Table, r: *Result) bool {
    const cap = capacity(@min(t.n, GROUPS));
    const bits: u32 = @ctz(cap);
    const mask = cap - 1;
    const slots = zeroed(u32, cap) orelse return false;
    defer free(@ptrCast(slots));
    var key: Vec(u32) = .{};
    var count: Vec(u32) = .{};
    var qty: Vec(u32) = .{};
    var low: Vec(u32) = .{};
    var high: Vec(u32) = .{};
    var sum: Vec(u64) = .{};
    defer for ([_]*Vec(u32){ &key, &count, &qty, &low, &high }) |v| v.deinit();
    defer sum.deinit();
    var i: u32 = 0;
    while (i < t.n) : (i += 1) {
        const k = t.grp[i];
        var s = slotOf(k, bits);
        var g = slots[s];
        while (g != 0 and key.data[g - 1] != k) {
            s = (s + 1) & mask;
            g = slots[s];
        }
        const rev = revenue(t, i);
        const p = t.price[i];
        if (g == 0) {
            slots[s] = @as(u32, @intCast(key.len)) + 1;
            if (!(key.push(k) and count.push(1) and qty.push(t.quantity[i]) and sum.push(rev) and low.push(p) and high.push(p))) return false;
        } else {
            g -= 1;
            count.data[g] += 1;
            qty.data[g] += t.quantity[i];
            sum.data[g] += rev;
            if (p < low.data[g]) low.data[g] = p;
            if (p > high.data[g]) high.data[g] = p;
        }
    }
    r.* = .{ .count = key.len, .total = 0, .digest = 0 };
    for (0..key.len) |g| {
        var h = fold(fold(fold(FNV_BASIS, key.data[g]), count.data[g]), qty.data[g]);
        h = fold(fold(h, @truncate(sum.data[g])), @truncate(sum.data[g] >> 32));
        r.digest +%= fold(fold(h, low.data[g]), high.data[g]);
        r.total += sum.data[g];
    }
    return true;
}

fn join(t: *const Table, r: *Result) bool {
    const cap = capacity(t.m);
    const bits: u32 = @ctz(cap);
    const mask = cap - 1;
    const slots = zeroed(u32, cap) orelse return false;
    defer free(@ptrCast(slots));
    var j: u32 = 0;
    while (j < t.m) : (j += 1) {
        var s = slotOf(t.dkey[j], bits);
        while (slots[s] != 0) s = (s + 1) & mask;
        slots[s] = j + 1;
    }
    var left: Vec(u32) = .{};
    var right: Vec(u32) = .{};
    defer left.deinit();
    defer right.deinit();
    var i: u32 = 0;
    while (i < t.n) : (i += 1) {
        const k = t.cust[i];
        var s = slotOf(k, bits);
        while (slots[s] != 0) : (s = (s + 1) & mask) {
            const e = slots[s];
            if (t.dkey[e - 1] == k) {
                if (!(left.push(i) and right.push(e - 1))) return false;
                break;
            }
        }
    }
    r.* = .{ .count = left.len, .total = 0, .digest = 0 };
    for (left.data[0..left.len], right.data[0..right.len]) |row, dim| {
        const region = t.region[dim];
        r.total += @as(u64, revenue(t, row)) * (region + 1);
        r.digest +%= fold(fold(fold(FNV_BASIS, row), dim), region);
    }
    return true;
}

/// Runs one query iteration; returns false when out of memory.
export fn columnar_run(t: *const Table, mode: u32, r: *Result) bool {
    return switch (mode) {
        0 => filter(t, r),
        1 => aggregate(t, r),
        else => join(t, r),
    };
}
