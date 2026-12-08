const std = @import("std");
extern "c" fn realloc(?*anyopaque, usize) ?*anyopaque;
const Buffer = extern struct { p: ?[*]u8, n: usize, cap: usize, ok: bool };
const Reader = struct {
    data: []const u8,
    pos: usize = 0,
    fn take(self: *Reader, n: usize) ![]const u8 {
        if (n > self.data.len - self.pos) return error.Invalid;
        const start = self.pos; self.pos += n; return self.data[start..self.pos];
    }
    fn byte(self: *Reader) !u8 { return (try self.take(1))[0]; }
    fn be(self: *Reader, n: usize) !u64 {
        var x: u64 = 0; for (0..n) |_| { x = (x << 8) | @as(u64, try self.byte()); } return x;
    }
    fn expect(self: *Reader, expected: []const u8) !void {
        if (!std.mem.eql(u8, try self.take(expected.len), expected)) return error.Invalid;
    }
    fn variable(self: *Reader) !u32 {
        var x: u32 = 0;
        for (0..5) |i| {
            const b = try self.byte(); if (i == 4 and b > 15) return error.Invalid;
            x |= @as(u32, b & 127) << @as(u5, @intCast(7 * i));
            if (b < 128) { if (i > 0 and b == 0) return error.Invalid; return x; }
        } return error.Invalid;
    }
    fn done(self: *const Reader) bool { return self.pos == self.data.len; }
};
const Writer = struct {
    b: *Buffer,
    fn ensure(self: *Writer, n: usize) !void {
        if (n > std.math.maxInt(usize) - self.b.n) return error.Invalid;
        const need = self.b.n + n;
        if (need <= self.b.cap) return;
        var cap: usize = if (self.b.cap == 0) 256 else self.b.cap;
        while (cap < need) {
            if (cap > std.math.maxInt(usize) / 2) { cap = need; break; }
            cap *= 2;
        }
        const current: ?*anyopaque = if (self.b.p) |p| @ptrCast(p) else null;
        self.b.p = @ptrCast(realloc(current, cap) orelse return error.OutOfMemory);
        self.b.cap = cap;
    }
    fn byte(self: *Writer, b: u8) !void { try self.ensure(1); self.b.p.?[self.b.n] = b; self.b.n += 1; }
    fn bytes(self: *Writer, data: []const u8) !void {
        try self.ensure(data.len); @memcpy(self.b.p.?[self.b.n..][0..data.len], data); self.b.n += data.len;
    }
    fn be(self: *Writer, x: u64, n: usize) !void {
        var i = n; while (i > 0) { i -= 1; try self.byte(@truncate(x >> @as(u6, @intCast(8*i)))); }
    }
    fn variable(self: *Writer, number: u32) !void {
        var x = number; while (x >= 128) { try self.byte(@as(u8, @truncate(x & 127)) | 128); x >>= 7; }
        try self.byte(@intCast(x));
    }
};
const Record = struct { id: u32, text: []const u8, values: [3]u32 };
fn rawGet(r: *Reader) !Record {
    const id: u32 = @intCast(try r.be(4)); const len: usize = @intCast(try r.be(4)); const text = try r.take(len);
    if (!std.unicode.utf8ValidateSlice(text)) return error.Invalid;
    var values: [3]u32 = undefined; for (&values) |*x| x.* = @intCast(try r.be(4));
    return .{ .id = id, .text = text, .values = values };
}
fn rawPut(w: *Writer, v: Record) !void {
    try w.be(v.id, 4); try w.be(v.text.len, 4); try w.bytes(v.text);
    for (v.values) |x| try w.be(x, 4);
}
fn mpUintPut(w: *Writer, x: u32) !void {
    if (x < 128) { try w.byte(@intCast(x)); } else if (x < 256) { try w.byte(0xcc); try w.be(x,1); }
    else if (x < 65536) { try w.byte(0xcd); try w.be(x,2); } else { try w.byte(0xce); try w.be(x,4); }
}
fn mpUintGet(r: *Reader) !u32 {
    const tag = try r.byte(); if (tag < 128) return tag;
    const width: usize, const min: u32 = switch (tag) { 0xcc => .{1,128}, 0xcd => .{2,256}, 0xce => .{4,65536}, else => return error.Invalid };
    const value: u32 = @intCast(try r.be(width)); if (value < min) return error.Invalid; return value;
}
fn mpTextPut(w: *Writer, n: usize) !void {
    if (n < 32) { try w.byte(0xa0 | @as(u8, @intCast(n))); } else if (n < 256) { try w.byte(0xd9); try w.be(n,1); }
    else if (n < 65536) { try w.byte(0xda); try w.be(n,2); } else { try w.byte(0xdb); try w.be(n,4); }
}
fn mpTextGet(r: *Reader) !usize {
    const tag = try r.byte(); if (tag >= 0xa0 and tag <= 0xbf) return tag & 31;
    const width: usize, const min: usize = switch (tag) { 0xd9 => .{1,32}, 0xda => .{2,256}, 0xdb => .{4,65536}, else => return error.Invalid };
    const n: usize = @intCast(try r.be(width)); if (n < min) return error.Invalid; return n;
}
fn cbPut(w: *Writer, major: u8, x: u32) !void {
    if (x < 24) { try w.byte(major*32+@as(u8,@intCast(x))); } else if (x < 256) { try w.byte(major*32+24); try w.be(x,1); }
    else if (x < 65536) { try w.byte(major*32+25); try w.be(x,2); } else { try w.byte(major*32+26); try w.be(x,4); }
}
fn cbGet(r: *Reader, major: u8) !u32 {
    const tag = try r.byte(); if (tag >> 5 != major) return error.Invalid;
    const x = tag & 31; if (x < 24) return x;
    const width: usize, const min: u32 = switch (x) { 24 => .{1,24}, 25 => .{2,256}, 26 => .{4,65536}, else => return error.Invalid };
    const value: u32 = @intCast(try r.be(width)); if (value < min) return error.Invalid; return value;
}
const mask = [_]u8{0x12,0x34,0x56,0x78};
fn encode(format: u32, data: []const u8, w: *Writer) !void {
    var r = Reader{ .data = data };
    while (!r.done()) {
        const start = r.pos; const v = try rawGet(&r);
        switch (format) {
            0 => {
                var encoded: [15]u8 = undefined; var p: usize = 0;
                for (v.values) |original| { var x = original; while (x >= 128) { encoded[p] = @as(u8,@truncate(x & 127)) | 128; p+=1; x >>= 7; } encoded[p]=@intCast(x); p+=1; }
                const len: u32 = @intCast(v.text.len);
                var id_len: u32 = 1; var x = v.id; while (x >= 128) { id_len += 1; x >>= 7; }
                var text_len: u32 = 1; x = len; while (x >= 128) { text_len += 1; x >>= 7; }
                const body = @as(u64,3) + id_len + text_len + len + 1 + p;
                if (body > std.math.maxInt(u32)) return error.Invalid;
                try w.variable(@intCast(body)); try w.byte(8); try w.variable(v.id); try w.byte(18); try w.variable(len);
                try w.bytes(v.text); try w.byte(26); try w.variable(@intCast(p)); try w.bytes(encoded[0..p]);
            },
            1 => { try w.bytes("\x83\xa2id"); try mpUintPut(w,v.id); try w.bytes("\xa4text"); try mpTextPut(w,v.text.len); try w.bytes(v.text); try w.bytes("\xa6values\x93"); for (v.values) |x| try mpUintPut(w,x); },
            2 => { try w.bytes("\xa3\x62id"); try cbPut(w,0,v.id); try w.bytes("\x64text"); try cbPut(w,3,@intCast(v.text.len)); try w.bytes(v.text); try w.bytes("\x66values\x83"); for (v.values) |x| try cbPut(w,0,x); },
            3 => { const len=r.pos-start; try w.byte(0x82);
                if (len < 126) { try w.byte(0x80 | @as(u8,@intCast(len))); } else if (len <= 65535) { try w.byte(0xfe); try w.be(len,2); } else { try w.byte(0xff); try w.be(len,8); }
                try w.bytes(&mask); for (0..len) |i| try w.byte(data[start+i] ^ mask[i&3]); },
            else => return error.Invalid,
        }
    }
}
fn decode(format: u32, data: []const u8, w: *Writer) !void {
    var r = Reader{ .data = data };
    while (!r.done()) {
        var v: Record = undefined;
        switch (format) {
            0 => {
                const n=try r.variable(); var b=Reader{ .data=try r.take(n) }; try b.expect("\x08"); v.id=try b.variable(); try b.expect("\x12");
                const len=try b.variable(); v.text=try b.take(len); if (!std.unicode.utf8ValidateSlice(v.text)) return error.Invalid;
                try b.expect("\x1a"); const psize=try b.variable(); var p=Reader{ .data=try b.take(psize) }; for (&v.values) |*x| x.*=try p.variable();
                if (!b.done() or !p.done()) return error.Invalid;
            },
            1 => { try r.expect("\x83\xa2id"); v.id=try mpUintGet(&r); try r.expect("\xa4text"); const len=try mpTextGet(&r); v.text=try r.take(len);
                if (!std.unicode.utf8ValidateSlice(v.text)) return error.Invalid; try r.expect("\xa6values\x93"); for (&v.values) |*x| x.*=try mpUintGet(&r); },
            2 => { try r.expect("\xa3\x62id"); v.id=try cbGet(&r,0); try r.expect("\x64text"); const len=try cbGet(&r,3); v.text=try r.take(len);
                if (!std.unicode.utf8ValidateSlice(v.text)) return error.Invalid; try r.expect("\x66values\x83"); for (&v.values) |*x| x.*=try cbGet(&r,0); },
            3 => { try r.expect("\x82"); const tag=try r.byte(); if (tag & 128 == 0) return error.Invalid; var len: u64 = tag & 127;
                if (len == 126) { len=try r.be(2); if (len < 126) return error.Invalid; }
                else if (len == 127) { len=try r.be(8); if (len < 65536 or len >> 63 != 0) return error.Invalid; }
                const key=try r.take(4); if (len > r.data.len-r.pos) return error.Invalid; const payload=try r.take(@intCast(len));
                const raw=try std.heap.c_allocator.alloc(u8,payload.len); defer std.heap.c_allocator.free(raw);
                for (payload,0..) |b,i| raw[i]=b^key[i&3]; var body=Reader{ .data=raw }; v=try rawGet(&body); if (!body.done()) return error.Invalid;
                try rawPut(w,v); continue; },
            else => return error.Invalid,
        }
        try rawPut(w,v);
    }
}
export fn wire_encode(format: u32, src: [*]const u8, len: usize, out: *Buffer) bool {
    var w=Writer{ .b=out }; encode(format,src[0..len],&w) catch return false; return true;
}
export fn wire_decode(format: u32, src: [*]const u8, len: usize, out: *Buffer) bool {
    var w=Writer{ .b=out }; decode(format,src[0..len],&w) catch return false; return true;
}
