const std = @import("std");
const Allocator = std.mem.Allocator;
const File = opaque {};
extern "c" fn fwrite([*]const u8, usize, usize, *File) usize;
const allocator = std.heap.page_allocator;

fn write(out: *File, bytes: []const u8) void {
    _ = fwrite(bytes.ptr, 1, bytes.len, out);
}

fn whitespace(c: u21) bool {
    return switch (c) {
        9...13, 32, 0x85, 0xa0, 0x1680, 0x2000...0x200a, 0x2028, 0x2029, 0x202f, 0x205f, 0x3000 => true,
        else => false,
    };
}

fn add(counts: *std.StringHashMap(u64), word: []const u8) Allocator.Error!void {
    if (word.len == 0) return;
    const entry = try counts.getOrPut(word);
    if (!entry.found_existing) entry.value_ptr.* = 0;
    entry.value_ptr.* += 1;
}

fn less(_: void, a: []const u8, b: []const u8) bool {
    return std.mem.lessThan(u8, a, b);
}

export fn words(input: [*]const u8, size: usize, out: *File) c_int {
    const data = input[0..size];
    var counts = std.StringHashMap(u64).init(allocator);
    defer counts.deinit();
    var start: usize = 0;
    var at: usize = 0;
    while (at < data.len) {
        const width = std.unicode.utf8ByteSequenceLength(data[at]) catch return 3;
        if (width > data.len - at) return 3;
        const scalar = std.unicode.utf8Decode(data[at..][0..width]) catch return 3;
        if (whitespace(scalar)) {
            add(&counts, data[start..at]) catch return 2;
            start = at + width;
        }
        at += width;
    }
    add(&counts, data[start..]) catch return 2;
    const keys = allocator.alloc([]const u8, counts.count()) catch return 2;
    defer allocator.free(keys);
    var iter = counts.keyIterator();
    for (keys) |*key| key.* = iter.next().?.*;
    std.mem.sort([]const u8, keys, {}, less);
    for (keys) |key| {
        var buffer: [24]u8 = undefined;
        const suffix = std.fmt.bufPrint(&buffer, "\t{d}\n", .{counts.get(key).?}) catch return 2;
        write(out, key);
        write(out, suffix);
    }
    return 0;
}

fn token(c: u8) bool {
    return std.ascii.isAlphanumeric(c) or std.mem.indexOfScalar(u8, "!#$%&'*+-.^_`|~", c) != null;
}

fn request(data: []const u8, out: *File) bool {
    var lines = std.mem.splitSequence(u8, data, "\r\n");
    var parts = std.mem.splitScalar(u8, lines.next() orelse return false, ' ');
    const method = parts.next() orelse return false;
    const target = parts.next() orelse return false;
    const version = parts.next() orelse return false;
    const http11 = std.mem.eql(u8, version, "HTTP/1.1");
    if (parts.next() != null or method.len == 0 or !std.mem.startsWith(u8, target, "/") or
        (!http11 and !std.mem.eql(u8, version, "HTTP/1.0"))) return false;
    for (method) |c| if (!token(c)) return false;
    for (target) |c| if (c < 33 or c > 126) return false;

    var host = false;
    while (lines.next()) |header| {
        if (header.len == 0) {
            // The final CRLF yields one final empty slice.
            const tail = lines.next() orelse return false;
            if (tail.len != 0 or lines.next() != null or (http11 and !host)) return false;
            write(out, if (std.mem.eql(u8, method, "GET")) "G\t" else "O\t");
            write(out, target);
            write(out, "\n");
            return true;
        }
        const colon = std.mem.indexOfScalar(u8, header, ':') orelse return false;
        if (colon == 0) return false;
        const name = header[0..colon];
        for (name) |c| if (!token(c)) return false;
        var nonempty = false;
        for (header[colon + 1 ..]) |c| {
            if (c != 9 and (c < 32 or c > 126)) return false;
            if (c > 32) nonempty = true;
        }
        if (std.ascii.eqlIgnoreCase(name, "content-length") or
            std.ascii.eqlIgnoreCase(name, "transfer-encoding")) return false;
        if (std.ascii.eqlIgnoreCase(name, "host")) {
            if (host or !nonempty) return false;
            host = true;
        }
    }
    return false;
}

export fn http(input: [*]const u8, size: usize, out: *File) c_int {
    var data = input[0..size];
    while (data.len > 0) {
        if (data.len < 2) return 3;
        const width = std.mem.readInt(u16, data[0..2], .little);
        data = data[2..];
        if (width > data.len) return 3;
        if (width > 8192) {
            write(out, "L\n");
        } else if (!request(data[0..width], out)) {
            write(out, "I\n");
        }
        data = data[width..];
    }
    return 0;
}
