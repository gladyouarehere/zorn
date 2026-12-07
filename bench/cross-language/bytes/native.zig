const std = @import("std");
const k = [_]u32{ 0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2 };
fn ror(x: u32, n: u5) u32 {
    return std.math.rotr(u32, x, n);
}
export fn sha256(data: [*]const u8, n: usize, h: [*]u32) void {
    const init = [_]u32{ 0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19 };
    for (0..8) |i| h[i] = init[i];
    const total = ((n + 72) / 64) * 64;
    const bits: u64 = @as(u64, @intCast(n)) * 8;
    var block: usize = 0;
    while (block < total) : (block += 64) {
        var w: [64]u32 = undefined;
        for (0..16) |i| {
            var word: u32 = 0;
            for (0..4) |j| {
                const p = block + i * 4 + j;
                const byte: u32 = if (p < n) data[p] else if (p == n) 128 else if (p >= total - 8) @intCast((bits >> @as(u6, @intCast((total - 1 - p) * 8))) & 255) else 0;
                word = (word << 8) | byte;
            }
            w[i] = word;
        }
        for (16..64) |i| {
            const x = w[i - 15];
            const y = w[i - 2];
            w[i] = w[i - 16] +% (ror(x, 7) ^ ror(x, 18) ^ (x >> 3)) +% w[i - 7] +% (ror(y, 17) ^ ror(y, 19) ^ (y >> 10));
        }
        var a = h[0];
        var b = h[1];
        var c = h[2];
        var d = h[3];
        var e = h[4];
        var f = h[5];
        var g = h[6];
        var z = h[7];
        for (0..64) |i| {
            const t1 = z +% (ror(e, 6) ^ ror(e, 11) ^ ror(e, 25)) +% ((e & f) ^ ((~e) & g)) +% k[i] +% w[i];
            const t2 = (ror(a, 2) ^ ror(a, 13) ^ ror(a, 22)) +% ((a & b) ^ (a & c) ^ (b & c));
            z = g;
            g = f;
            f = e;
            e = d +% t1;
            d = c;
            c = b;
            b = a;
            a = t1 +% t2;
        }
        const values = [_]u32{ a, b, c, d, e, f, g, z };
        for (0..8) |i| h[i] +%= values[i];
    }
}
export fn crc32(data: [*]const u8, n: usize) u32 {
    var table: [256]u32 = undefined;
    for (0..256) |i| {
        var c: u32 = @intCast(i);
        for (0..8) |_| {
            c = (c >> 1) ^ (if (c & 1 != 0) @as(u32, 0xedb88320) else 0);
        }
        table[i] = c;
    }
    var c: u32 = 0xffffffff;
    for (0..n) |i| c = table[(c ^ data[i]) & 255] ^ (c >> 8);
    return c ^ 0xffffffff;
}
export fn fnv1a(data: [*]const u8, n: usize) u32 {
    var h: u32 = 2166136261;
    for (0..n) |i| h = (h ^ data[i]) *% 16777619;
    return h;
}
fn ext(out: [*]u8, o: *usize, length: usize) void {
    var n = length;
    while (n >= 255) {
        out[o.*] = 255;
        o.* += 1;
        n -= 255;
    }
    out[o.*] = @intCast(n);
    o.* += 1;
}
export fn compress_block(data: [*]const u8, n: usize, out: [*]u8) usize {
    var table: [4096]u32 = undefined;
    @memset(&table, 0);
    var anchor: usize = 0;
    var pos: usize = 0;
    var o: usize = 0;
    while (pos + 12 <= n) {
        const word = @as(u32, data[pos]) | (@as(u32, data[pos + 1]) << 8) | (@as(u32, data[pos + 2]) << 16) | (@as(u32, data[pos + 3]) << 24);
        const slot = (word *% 2654435761) >> 20;
        const previous = table[slot];
        table[slot] = @intCast(pos + 1);
        if (previous == 0) {
            pos += 1;
            continue;
        }
        const candidate: usize = previous - 1;
        const offset = pos - candidate;
        if (offset > 65535 or data[candidate] != data[pos] or data[candidate + 1] != data[pos + 1] or data[candidate + 2] != data[pos + 2] or data[candidate + 3] != data[pos + 3]) {
            pos += 1;
            continue;
        }
        const start = pos;
        var len: usize = 4;
        while (pos + len < n - 5 and data[candidate + len] == data[pos + len]) len += 1;
        pos += len;
        const lit = start - anchor;
        const extra = len - 4;
        const token: usize = @as(usize, @min(lit, 15)) * @as(usize, 16) + @as(usize, @min(extra, 15));
        out[o] = @intCast(token);
        o += 1;
        if (lit >= 15) ext(out, &o, lit - 15);
        for (anchor..start) |i| {
            out[o] = data[i];
            o += 1;
        }
        out[o] = @truncate(offset);
        out[o + 1] = @truncate(offset >> 8);
        o += 2;
        if (extra >= 15) ext(out, &o, extra - 15);
        anchor = pos;
    }
    const lit = n - anchor;
    const token: usize = @as(usize, @min(lit, 15)) * @as(usize, 16);
    out[o] = @intCast(token);
    o += 1;
    if (lit >= 15) ext(out, &o, lit - 15);
    for (anchor..n) |i| {
        out[o] = data[i];
        o += 1;
    }
    return o;
}
export fn decompress_block(data: [*]const u8, n: usize, out: [*]u8, capacity: usize, written: *usize) bool {
    var p: usize = 0;
    var o: usize = 0;
    while (p < n) {
        const token = data[p];
        p += 1;
        var lit: usize = token >> 4;
        if (lit == 15) {
            while (true) {
                if (p == n) return false;
                const x = data[p];
                p += 1;
                lit += x;
                if (x != 255) break;
            }
        }
        if (lit > n - p or lit > capacity - o) return false;
        for (0..lit) |_| {
            out[o] = data[p];
            o += 1;
            p += 1;
        }
        if (p == n) {
            written.* = o;
            return true;
        }
        if (n - p < 2) return false;
        const off = @as(usize, data[p]) | (@as(usize, data[p + 1]) << 8);
        p += 2;
        if (off == 0 or off > o) return false;
        var len: usize = (token & 15) + 4;
        if (len == 19) {
            while (true) {
                if (p == n) return false;
                const x = data[p];
                p += 1;
                len += x;
                if (x != 255) break;
            }
        }
        if (len > capacity - o) return false;
        for (0..len) |_| {
            out[o] = out[o - off];
            o += 1;
        }
    }
    written.* = o;
    return true;
}
