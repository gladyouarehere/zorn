const std = @import("std");
const Result = struct { accepted: bool, checksum: u64 };
const rejected = Result{ .accepted = false, .checksum = 0 };

fn csv(s: []const u8) Result {
    var i: usize = 0;
    var state: u8 = 0;
    var fields: u64 = 1;
    var sum: u64 = 0;
    while (i < s.len) : (i += 1) {
        const c = s[i];
        if (state == 2) {
            if (c == '"') {
                if (i + 1 < s.len and s[i + 1] == '"') { sum += 34; i += 1; } else { state = 3; }
            } else {
                if ((c < 32 and c != '\r' and c != '\n') or c == 127) return rejected;
                sum += c;
            }
        } else if (c == ',') { fields += 1; state = 0;
        } else if (c == '\r' and i + 1 < s.len and s[i + 1] == '\n') {
            if (fields != 4) return rejected;
            sum += fields * 13 + 257; fields = 1; state = 0; i += 1;
        } else if (c == '\r' or c == '\n' or state == 3) { return rejected;
        } else if (c == '"') { if (state != 0) return rejected; state = 2;
        } else { if (c < 32 or c == 127) return rejected; state = 1; sum += c; }
    }
    if (state == 2) return rejected;
    if (state != 0 or fields != 1) { if (fields != 4) return rejected; sum += fields * 13 + 257; }
    return .{ .accepted = true, .checksum = sum };
}
fn take(s: *[]const u8, delimiter: []const u8) ?[]const u8 {
    const pos = std.mem.indexOf(u8, s.*, delimiter) orelse return null;
    const part = s.*[0..pos];
    s.* = s.*[pos + delimiter.len..];
    return part;
}
fn number(s: []const u8, max: u64) ?u64 {
    if (s.len == 0) return null;
    var v: u64 = 0;
    for (s) |c| {
        if (c < '0' or c > '9' or v > (max - (c - '0')) / 10) return null;
        v = v * 10 + c - '0';
    }
    return v;
}
fn any(s: []const u8, chars: []const u8) bool {
    for (s) |c| if (std.mem.indexOfScalar(u8, chars, c) != null) return true;
    return false;
}
fn logparse(input: []const u8) Result {
    var s = input;
    var sum: u64 = 0;
    while (s.len != 0) {
        const line = take(&s, "\n") orelse return rejected;
        for (line) |c| sum += c;
        sum += 10 + 257;
        var rest = line;
        var ip = take(&rest, " - ") orelse return rejected;
        for (0..4) |i| {
            const part = if (i < 3) take(&ip, ".") orelse return rejected else ip;
            if (part.len > 3 or number(part, 255) == null) return rejected;
        }
        const user = take(&rest, " [") orelse return rejected;
        if (user.len == 0 or any(user, " \r\n")) return rejected;
        const date = take(&rest, "] \"") orelse return rejected;
        if (date.len == 0 or any(date, "[]\r\n")) return rejected;
        const method = take(&rest, " ") orelse return rejected;
        if (method.len == 0) return rejected;
        for (method) |c| if (c < 'A' or c > 'Z') return rejected;
        const path = take(&rest, " ") orelse return rejected;
        if (path.len == 0 or any(path, "\r\n") or !std.mem.startsWith(u8, rest, "HTTP/1.1\" ")) return rejected;
        rest = rest[10..];
        const code = take(&rest, " ") orelse return rejected;
        if (code.len != 3) return rejected;
        const status = number(code, 599) orelse return rejected;
        if (status < 100) return rejected;
        const count = number(rest, 4294967295) orelse return rejected;
        sum += status * 13 + count;
    }
    return .{ .accepted = true, .checksum = sum };
}
export fn zig_text(ptr: [*]const u8, len: usize, op: u32, checksum: *u64, allocations: *u64) bool {
    checksum.* = 0;
    allocations.* = 0;
    const input = ptr[0..len];
    if (!std.unicode.utf8ValidateSlice(input)) return false;
    const allocator = std.heap.c_allocator;
    const text = allocator.dupe(u8, input) catch return false;
    if (len != 0) allocations.* += 1;
    defer allocator.free(text);
    var sum: u64 = 0;
    switch (op) {
        0 => sum = @intCast(len),
        1 => {
            var pos: usize = 0;
            while (std.mem.indexOfPos(u8, text, pos, "needle")) |found| {
                sum += @as(u64, @intCast(found)) + 257;
                pos = found + 6;
            }
        },
        2 => {
            var pos: usize = 0;
            while (pos < len) {
                var end = @min(pos + 4096, len);
                while (end < len and (text[end] & 0xc0) == 0x80) : (end += 1) {}
                const part = allocator.dupe(u8, text[pos..end]) catch return false;
                allocations.* += 1;
                sum += @as(u64, @intCast(part.len)) + part[0];
                allocator.free(part);
                pos = end;
            }
        },
        3 => {
            var pos: usize = 0;
            while (pos < len) {
                const n = std.unicode.utf8ByteSequenceLength(text[pos]) catch unreachable;
                sum += std.unicode.utf8Decode(text[pos..][0..n]) catch unreachable;
                pos += n;
            }
        },
        4, 5 => {
            const result = if (op == 4) csv(text) else logparse(text);
            checksum.* = result.checksum;
            return result.accepted;
        },
        else => return false,
    }
    checksum.* = sum;
    return true;
}
