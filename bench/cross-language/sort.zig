// Pure Zig kernels; the C launcher handles input, timing, and validation.
const Text = [*:0]const u8;

fn compare(comptime T: type, a: T, b: T) i32 {
    if (T == i64) {
        if (a < b) return -1;
        if (a > b) return 1;
    } else {
        for (0..10) |i| {
            if (a[i] < b[i]) return -1;
            if (a[i] > b[i]) return 1;
        }
    }
    return 0;
}
fn exchange(comptime T: type, a: [*]T, i: usize, j: usize) void {
    const t = a[i]; a[i] = a[j]; a[j] = t;
}
fn quick(comptime T: type, a: [*]T, lo: usize, hi: usize) void {
    if (hi - lo < 2) return;
    const pivot = a[lo + (hi - lo) / 2];
    var lt = lo;
    var i = lo;
    var gt = hi;
    while (i < gt) {
        const order = compare(T, a[i], pivot);
        if (order < 0) {
            exchange(T, a, lt, i); lt += 1; i += 1;
        } else if (order > 0) {
            gt -= 1; exchange(T, a, i, gt);
        } else i += 1;
    }
    quick(T, a, lo, lt); quick(T, a, gt, hi);
}
fn mergeSort(comptime T: type, ap: *[*]T, bp: *[*]T, n: usize) void {
    var a = ap.*; var b = bp.*;
    var width: usize = 1;
    while (width < n) : (width *= 2) {
        var start: usize = 0;
        while (start < n) {
            const mid = @min(start + width, n); const end = @min(mid + width, n);
            var left = start; var right = mid; var out = start;
            while (left < mid and right < end) : (out += 1) {
                if (compare(T, a[left], a[right]) <= 0) { b[out] = a[left]; left += 1; }
                else { b[out] = a[right]; right += 1; }
            }
            while (left < mid) : (out += 1) { b[out] = a[left]; left += 1; }
            while (right < end) : (out += 1) { b[out] = a[right]; right += 1; }
            start = end;
        }
        const tmp = a; a = b; b = tmp;
    }
    ap.* = a; bp.* = b;
}
fn sift(comptime T: type, a: [*]T, first: usize, end: usize) void {
    var root = first;
    while (root * 2 + 1 < end) {
        var child = root * 2 + 1;
        if (child + 1 < end and compare(T, a[child], a[child + 1]) < 0) child += 1;
        if (compare(T, a[root], a[child]) >= 0) return;
        exchange(T, a, root, child); root = child;
    }
}
fn heapSort(comptime T: type, a: [*]T, n: usize) void {
    var start = n / 2;
    while (start > 0) { start -= 1; sift(T, a, start, n); }
    var end = n;
    while (end > 1) { end -= 1; exchange(T, a, 0, end); sift(T, a, 0, end); }
}
fn digit(comptime T: type, value: T, pass: usize) usize {
    if (T == i64) {
        const key: u32 = @intCast(value + 2147483648);
        return @intCast((key >> @as(u5, @intCast(pass * 8))) & 255);
    } else return value[9 - pass];
}
fn radixSort(comptime T: type, ap: *[*]T, bp: *[*]T, n: usize) void {
    var a = ap.*; var b = bp.*;
    const passes = if (T == i64) 4 else 10;
    for (0..passes) |pass| {
        var count: [256]usize = undefined;
        @memset(&count, 0);
        for (0..n) |i| count[digit(T, a[i], pass)] += 1;
        var position: usize = 0;
        for (&count) |*c| { const len = c.*; c.* = position; position += len; }
        for (0..n) |i| {
            const d = digit(T, a[i], pass); b[count[d]] = a[i]; count[d] += 1;
        }
        const tmp = a; a = b; b = tmp;
    }
    ap.* = a; bp.* = b;
}
fn searches(comptime T: type, a: [*]T, n: usize, answers: [*]usize) void {
    const missing: T = if (T == i64) 2147483648 else "~~~~~~~~~~";
    for (0..n) |q| {
        const key = if (q % 2 == 0) a[(q * 7919) % n] else missing;
        var lo: usize = 0; var hi = n;
        while (lo < hi) {
            const mid = lo + (hi - lo) / 2;
            if (compare(T, a[mid], key) < 0) lo = mid + 1 else hi = mid;
        }
        answers[q] = lo;
    }
}
fn execute(comptime T: type, a: *[*]T, b: *[*]T, n: usize, algorithm: u32, answers: ?[*]usize) void {
    switch (algorithm) {
        0 => quick(T, a.*, 0, n),
        1 => mergeSort(T, a, b, n),
        2 => heapSort(T, a.*, n),
        3 => radixSort(T, a, b, n),
        4 => searches(T, a.*, n, answers.?),
        else => unreachable,
    }
}
export fn zig_number_execute(a: *[*]i64, b: *[*]i64, n: usize, algorithm: u32, answers: ?[*]usize) void {
    execute(i64, a, b, n, algorithm, answers);
}
export fn zig_text_execute(a: *[*]Text, b: *[*]Text, n: usize, algorithm: u32, answers: ?[*]usize) void {
    execute(Text, a, b, n, algorithm, answers);
}
