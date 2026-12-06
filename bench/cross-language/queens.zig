// Port of Are We Fast Yet's Queens benchmark (see AWFY-LICENSE.md).
const std = @import("std");

const Board = struct {
    free_rows: [8]bool,
    free_maxs: [16]bool,
    free_mins: [16]bool,
    queen_rows: [8]i32,
};

fn getRowColumn(board: *const Board, row: usize, column: usize) bool {
    return board.free_rows[row] and board.free_maxs[column + row] and board.free_mins[column + 7 - row];
}

fn setRowColumn(board: *Board, row: usize, column: usize, free: bool) void {
    board.free_rows[row] = free;
    board.free_maxs[column + row] = free;
    board.free_mins[column + 7 - row] = free;
}

fn placeQueen(board: *Board, column: usize) bool {
    for (0..8) |row| {
        if (getRowColumn(board, row, column)) {
            board.queen_rows[row] = @intCast(column);
            setRowColumn(board, row, column, false);
            if (column == 7) return true;
            if (placeQueen(board, column + 1)) return true;
            setRowColumn(board, row, column, true);
        }
    }
    return false;
}

fn solve() bool {
    var board: Board = undefined;
    @memset(&board.free_rows, true);
    @memset(&board.free_maxs, true);
    @memset(&board.free_mins, true);
    @memset(&board.queen_rows, -1);
    std.mem.doNotOptimizeAway(&board);
    const result = placeQueen(&board, 0);
    std.mem.doNotOptimizeAway(&board);
    if (!result) return false;
    var cols_sum: i32 = 0;
    for (board.queen_rows) |column| {
        if (column < 0) return false;
        cols_sum += column;
    }
    return cols_sum == 28;
}

export fn awfy_kernel(_: u32) u64 {
    var result = true;
    for (0..10) |_| {
        result = result and solve();
    }
    return @intFromBool(result);
}

test "queens checksum" {
    try std.testing.expectEqual(@as(u64, 1), awfy_kernel(8));
}
