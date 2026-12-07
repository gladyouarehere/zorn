const std = @import("std");
const allocator = std.heap.c_allocator;
const Block = [4096]u8;
const Table = struct { blocks: [](*Block) };

export fn table_create(count: usize) ?*anyopaque {
    const table = allocator.create(Table) catch return null;
    const blocks = allocator.alloc(*Block, count) catch {
        allocator.destroy(table);
        return null;
    };
    var created: usize = 0;
    while (created < count) : (created += 1) {
        const block = allocator.create(Block) catch {
            for (blocks[0..created]) |item| allocator.destroy(item);
            allocator.free(blocks);
            allocator.destroy(table);
            return null;
        };
        @memset(block, 0);
        block[0] = 1;
        block[4095] = 2;
        blocks[created] = block;
    }
    table.* = .{ .blocks = blocks };
    return @ptrCast(table);
}

export fn table_checksum(ptr: *const anyopaque) u64 {
    const table: *const Table = @ptrCast(@alignCast(ptr));
    var sum: u64 = 0;
    for (table.blocks) |block| sum += @as(u64, block[0]) + @as(u64, block[4095]);
    return sum;
}

export fn table_destroy(ptr: *anyopaque) void {
    const table: *Table = @ptrCast(@alignCast(ptr));
    for (table.blocks) |block| allocator.destroy(block);
    allocator.free(table.blocks);
    allocator.destroy(table);
}
