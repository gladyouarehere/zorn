// Thompson NFA simulation, lazily built DFA, and source lexer in Zig (README.md).
const std = @import("std");
const gpa = std.heap.c_allocator;

const OP_MATCH: u8 = 0;
const OP_RANGE: u8 = 1;
const OP_SPLIT: u8 = 2;
const OP_JMP: u8 = 3;
const DFA_LIMIT: u32 = 10000;
const TABLE_SIZE: u32 = 2 * DFA_LIMIT;

const Nfa = struct {
    n: u32,
    start: u32,
    op: []u8,
    lo: []u8,
    hi: []u8,
    x: []u32,
    y: []u32,
    mark: []u32, // visited marks of the current closure
    gen: u32 = 0,
    stack: []u32,

    fn load(p: []const u8) error{ Invalid, OutOfMemory }!Nfa {
        if (p.len < 8 or !std.mem.eql(u8, p[0..4], "ZRX1")) return error.Invalid;
        const n = @as(u32, p[4]) | @as(u32, p[5]) << 8;
        const start = @as(u32, p[6]) | @as(u32, p[7]) << 8;
        if (n == 0 or start >= n or p.len != 8 + @as(usize, n) * 8) return error.Invalid;
        const bytes = try gpa.alloc(u8, n * 3);
        errdefer gpa.free(bytes);
        const words = try gpa.alloc(u32, n * 4);
        errdefer gpa.free(words);
        var m = Nfa{
            .n = n, .start = start,
            .op = bytes[0..n], .lo = bytes[n .. 2 * n], .hi = bytes[2 * n ..],
            .x = words[0..n], .y = words[n .. 2 * n], .mark = words[2 * n .. 3 * n], .stack = words[3 * n ..],
        };
        @memset(m.mark, 0);
        for (0..n) |i| {
            const q = p[8 + i * 8 ..][0..8];
            m.op[i] = q[0];
            m.lo[i] = q[1];
            m.hi[i] = q[2];
            m.x[i] = @as(u32, q[4]) | @as(u32, q[5]) << 8;
            m.y[i] = @as(u32, q[6]) | @as(u32, q[7]) << 8;
            if (m.op[i] > OP_JMP or m.x[i] >= n or m.y[i] >= n) return error.Invalid;
        }
        return m;
    }

    fn deinit(m: *Nfa) void {
        gpa.free(m.op.ptr[0 .. m.n * 3]);
        gpa.free(m.x.ptr[0 .. m.n * 4]);
    }

    fn nextGen(m: *Nfa) void {
        m.gen +%= 1;
        if (m.gen == 0) {
            @memset(m.mark, 0);
            m.gen = 1;
        }
    }

    /// Add the closure of s to list (RANGE and MATCH states only); returns the new length.
    fn add(m: *Nfa, s0: u32, list: []u32, len0: usize) usize {
        // Marking on push keeps every state on the stack at most once.
        var len = len0;
        if (m.mark[s0] == m.gen) return len;
        m.mark[s0] = m.gen;
        var top: usize = 0;
        m.stack[top] = s0;
        top += 1;
        while (top > 0) {
            top -= 1;
            const s = m.stack[top];
            var succ: [2]u32 = undefined;
            var count: usize = 0;
            switch (m.op[s]) {
                OP_SPLIT => {
                    succ = .{ m.x[s], m.y[s] };
                    count = 2;
                },
                OP_JMP => {
                    succ[0] = m.x[s];
                    count = 1;
                },
                else => {
                    list[len] = s;
                    len += 1;
                },
            }
            for (succ[0..count]) |t| {
                if (m.mark[t] != m.gen) {
                    m.mark[t] = m.gen;
                    m.stack[top] = t;
                    top += 1;
                }
            }
        }
        return len;
    }
};

/// Returns the position after the next '\n', or the end of input.
fn skipLine(in: []const u8, pos: usize) usize {
    if (pos >= in.len) return in.len;
    return if (std.mem.indexOfScalarPos(u8, in, pos, '\n')) |i| i + 1 else in.len;
}

fn anyMatch(m: *const Nfa, set: []const u32) bool {
    for (set) |s| if (m.op[s] == OP_MATCH) return true;
    return false;
}

export fn rx_nfa(prog: [*]const u8, prog_len: usize, in_ptr: [*]const u8, n: usize, out: [*]u64) c_int {
    var m = Nfa.load(prog[0..prog_len]) catch return -1;
    defer m.deinit();
    const in = in_ptr[0..n];
    var cur = gpa.alloc(u32, m.n) catch return -1;
    defer gpa.free(cur);
    var nxt = gpa.alloc(u32, m.n) catch return -1;
    defer gpa.free(nxt);
    var lines: u64 = 0;
    var matched: u64 = 0;
    var linesum: u64 = 0;
    var steps: u64 = 0;
    var pos: usize = 0;
    while (pos < n) {
        lines += 1;
        m.nextGen();
        var len = m.add(m.start, cur, 0);
        var accept = anyMatch(&m, cur[0..len]);
        while (pos < n and in[pos] != '\n' and !accept) {
            const c = in[pos];
            pos += 1;
            m.nextGen();
            var next_len: usize = 0;
            for (cur[0..len]) |s| {
                if (m.op[s] != OP_RANGE) continue;
                steps += 1;
                if (m.lo[s] <= c and c <= m.hi[s]) next_len = m.add(m.x[s], nxt, next_len);
            }
            next_len = m.add(m.start, nxt, next_len);
            accept = anyMatch(&m, nxt[0..next_len]);
            std.mem.swap([]u32, &cur, &nxt);
            len = next_len;
        }
        if (accept) {
            matched += 1;
            linesum += lines;
        }
        pos = skipLine(in, pos);
    }
    out[0..4].* = .{ lines, matched, linesum, steps };
    return 0;
}

const Dfa = struct {
    trans: std.ArrayList(i32) = .empty, // states * 256, -1 = not built yet
    offset: std.ArrayList(u32) = .empty, // states + 1 offsets into members
    members: std.ArrayList(u32) = .empty,
    accept: std.ArrayList(bool) = .empty,
    table: []i32, // open addressing, 2 * DFA_LIMIT slots

    fn deinit(d: *Dfa) void {
        d.trans.deinit(gpa);
        d.offset.deinit(gpa);
        d.members.deinit(gpa);
        d.accept.deinit(gpa);
        gpa.free(d.table);
    }

    fn count(d: *const Dfa) u32 {
        return @intCast(d.accept.items.len);
    }

    /// Intern the sorted set; returns its state id or an error at the limit.
    fn intern(d: *Dfa, m: *const Nfa, set: []u32) error{ Limit, OutOfMemory }!u32 {
        std.mem.sort(u32, set, {}, std.sort.asc(u32));
        var h: u32 = 2166136261;
        for (set) |s| h = (h ^ s) *% 16777619;
        var slot = h % TABLE_SIZE;
        while (true) : (slot = (slot + 1) % TABLE_SIZE) {
            const id = d.table[slot];
            if (id < 0) {
                if (d.count() == DFA_LIMIT) return error.Limit;
                const new = d.count();
                d.table[slot] = @intCast(new);
                try d.members.appendSlice(gpa, set);
                try d.offset.append(gpa, @intCast(d.members.items.len));
                try d.accept.append(gpa, anyMatch(m, set));
                try d.trans.appendNTimes(gpa, -1, 256);
                return new;
            }
            const u: usize = @intCast(id);
            const a = d.offset.items[u];
            const b = d.offset.items[u + 1];
            if (std.mem.eql(u32, d.members.items[a..b], set)) return @intCast(id);
        }
    }
};

export fn rx_dfa(prog: [*]const u8, prog_len: usize, in_ptr: [*]const u8, n: usize, out: [*]u64) c_int {
    var m = Nfa.load(prog[0..prog_len]) catch return -1;
    defer m.deinit();
    const in = in_ptr[0..n];
    const set = gpa.alloc(u32, m.n) catch return -1;
    defer gpa.free(set);
    var d = Dfa{ .table = gpa.alloc(i32, TABLE_SIZE) catch return -1 };
    defer d.deinit();
    @memset(d.table, -1);
    d.offset.append(gpa, 0) catch return -1;
    m.nextGen();
    const initial = d.intern(&m, set[0..m.add(m.start, set, 0)]) catch return -1;
    var lines: u64 = 0;
    var matched: u64 = 0;
    var linesum: u64 = 0;
    var pos: usize = 0;
    while (pos < n) {
        lines += 1;
        var s = initial;
        while (pos < n and in[pos] != '\n' and !d.accept.items[s]) {
            const c = in[pos];
            pos += 1;
            var t = d.trans.items[@as(usize, s) * 256 + c];
            if (t < 0) {
                m.nextGen();
                var len: usize = 0;
                for (d.members.items[d.offset.items[s]..d.offset.items[s + 1]]) |q| {
                    if (m.op[q] == OP_RANGE and m.lo[q] <= c and c <= m.hi[q]) len = m.add(m.x[q], set, len);
                }
                len = m.add(m.start, set, len);
                t = @intCast(d.intern(&m, set[0..len]) catch return -1);
                d.trans.items[@as(usize, s) * 256 + c] = t;
            }
            s = @intCast(t);
        }
        if (d.accept.items[s]) {
            matched += 1;
            linesum += lines;
        }
        pos = skipLine(in, pos);
    }
    out[0..4].* = .{ lines, matched, linesum, d.count() };
    return 0;
}

// --- Lexer -------------------------------------------------------------------

const K_IDENT = 1;
const K_KEYWORD = 2;
const K_INT = 3;
const K_FLOAT = 4;
const K_STRING = 5;
const K_PUNCT = 6;
const K_COMMENT = 7;
// Byte classes: 1 identifier start, 2 digit, 4 whitespace, 8 single-byte punctuation.
const C_ALPHA: u8 = 1;
const C_DIGIT: u8 = 2;
const C_SPACE: u8 = 4;
const C_PUNCT: u8 = 8;

fn classes() [256]u8 {
    var t: [256]u8 = @splat(0);
    for ('A'..'Z' + 1) |c| {
        t[c] = C_ALPHA;
        t[c + 32] = C_ALPHA;
    }
    t['_'] = C_ALPHA;
    for ('0'..'9' + 1) |c| t[c] = C_DIGIT;
    for (" \t\r\n") |c| t[c] = C_SPACE;
    for ("{}()[],;:.+-*/%<>=!&|^~?@#") |c| t[c] = C_PUNCT;
    return t;
}

/// Keywords packed little-endian into an integer (all are at most 6 bytes).
fn keyword(s: []const u8) bool {
    if (s.len > 6) return false;
    var w: u64 = 0;
    var i = s.len;
    while (i > 0) {
        i -= 1;
        w = w * 256 + s[i];
    }
    return switch (w) {
        28262, 7628140, 7632237, 26217, 1702063205, 435610544247, 7499622, 28265, 121437875889522,
        127970521019507, 1819043171, 1702195828, 435728179558, 1819047278, 448345170285, 500186443369 => true,
        else => false,
    };
}

/// Two-byte operators as first + 256 * second.
fn punct2(pair: u32) bool {
    return switch (pair) {
        15917, 15677, 15649, 15676, 15678, 9766, 31868, 11822, 15659, 15661, 15658, 15663, 14906, 15933 => true,
        else => false,
    };
}

export fn lex(in_ptr: [*]const u8, n: usize, out: [*]u64) c_int {
    const in = in_ptr[0..n];
    const t = classes();
    var h: u32 = 2166136261;
    var tokens: u64 = 0;
    var counts: [8]u64 = @splat(0);
    var pos: usize = 0;
    while (pos < n) {
        const c = in[pos];
        const cls = t[c];
        const start = pos;
        var kind: usize = undefined;
        if (cls == C_SPACE) {
            pos += 1;
            continue;
        }
        if (c == '/' and pos + 1 < n and in[pos + 1] == '/') {
            while (pos < n and in[pos] != '\n') pos += 1;
            kind = K_COMMENT;
        } else if (cls == C_ALPHA) {
            pos += 1;
            while (pos < n and t[in[pos]] & (C_ALPHA | C_DIGIT) != 0) pos += 1;
            kind = if (keyword(in[start..pos])) K_KEYWORD else K_IDENT;
        } else if (cls == C_DIGIT) {
            kind = K_INT;
            while (pos < n and t[in[pos]] == C_DIGIT) pos += 1;
            if (pos + 1 < n and in[pos] == '.' and t[in[pos + 1]] == C_DIGIT) {
                pos += 2;
                while (pos < n and t[in[pos]] == C_DIGIT) pos += 1;
                kind = K_FLOAT;
            }
            if (pos < n and in[pos] | 32 == 'e') {
                var q = pos + 1;
                if (q < n and (in[q] == '+' or in[q] == '-')) q += 1;
                if (q < n and t[in[q]] == C_DIGIT) {
                    pos = q;
                    while (pos < n and t[in[pos]] == C_DIGIT) pos += 1;
                    kind = K_FLOAT;
                }
            }
            while (pos < n and t[in[pos]] & (C_ALPHA | C_DIGIT) != 0) pos += 1;
        } else if (c == '"') {
            pos += 1;
            while (true) {
                if (pos >= n or in[pos] == '\n') {
                    out[0] = start;
                    return 1;
                }
                const d = in[pos];
                pos += 1;
                if (d == '"') break;
                if (d == '\\') {
                    if (pos >= n or in[pos] == '\n') {
                        out[0] = start;
                        return 1;
                    }
                    pos += 1;
                }
            }
            kind = K_STRING;
        } else {
            if (pos + 1 < n and punct2(@as(u32, c) + 256 * @as(u32, in[pos + 1]))) {
                pos += 2;
            } else if (cls == C_PUNCT) {
                pos += 1;
            } else {
                out[0] = start;
                return 1;
            }
            kind = K_PUNCT;
        }
        tokens += 1;
        counts[kind] += 1;
        h = (h ^ @as(u32, @intCast(kind))) *% 16777619;
        h = (h ^ @as(u32, @truncate(start))) *% 16777619;
        h = (h ^ @as(u32, @truncate(pos - start))) *% 16777619;
    }
    out[0] = tokens;
    out[1] = h;
    @memcpy(out[2..9], counts[1..8]);
    return 0;
}
