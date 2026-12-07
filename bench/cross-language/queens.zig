// Port of Are We Fast Yet's Queens benchmark (see AWFY-LICENSE.md).
const std = @import("std");

const Board = struct {
    free_rows: [12]bool,
    free_maxs: [24]bool,
    free_mins: [24]bool,
    queen_rows: [12]i32,
};

fn getRowColumn(board: *const Board, row: usize, column: usize, size: usize) bool {
    return board.free_rows[row] and board.free_maxs[column + row] and board.free_mins[column + size - 1 - row];
}

fn setRowColumn(board: *Board, row: usize, column: usize, size: usize, free: bool) void {
    board.free_rows[row] = free;
    board.free_maxs[column + row] = free;
    board.free_mins[column + size - 1 - row] = free;
}

fn placeQueen(board: *Board, column: usize, size: usize) bool {
    for (0..size) |row| {
        if (getRowColumn(board, row, column, size)) {
            board.queen_rows[row] = @intCast(column);
            setRowColumn(board, row, column, size, false);
            if (column + 1 == size) return true;
            if (placeQueen(board, column + 1, size)) return true;
            setRowColumn(board, row, column, size, true);
        }
    }
    return false;
}

fn solve(size: usize) bool {
    var board: Board = undefined;
    @memset(&board.free_rows, true);
    @memset(&board.free_maxs, true);
    @memset(&board.free_mins, true);
    @memset(&board.queen_rows, -1);
    std.mem.doNotOptimizeAway(&board);
    const result = placeQueen(&board, 0, size);
    std.mem.doNotOptimizeAway(&board);
    if (!result) return false;
    var cols_sum: i32 = 0;
    for (board.queen_rows[0..size]) |column| {
        if (column < 0) return false;
        cols_sum += column;
    }
    return cols_sum == @as(i32, @intCast(size * (size - 1) / 2));
}

export fn awfy_kernel(size: u32) u64 {
    var result = true;
    for (0..10) |_| {
        result = result and solve(@intCast(size));
    }
    return @intFromBool(result);
}

test "queens checksum" {
    try std.testing.expectEqual(@as(u64, 1), awfy_kernel(1));
    try std.testing.expectEqual(@as(u64, 0), awfy_kernel(2));
    try std.testing.expectEqual(@as(u64, 1), awfy_kernel(4));
    try std.testing.expectEqual(@as(u64, 1), awfy_kernel(8));
}
