// Port of Are We Fast Yet's Queens benchmark (MIT, see AWFY-LICENSE.md).
use std::hint::black_box;

struct Board {
    free_rows: [bool; 12],
    free_maxs: [bool; 24],
    free_mins: [bool; 24],
    queen_rows: [i32; 12],
}

fn get_row_column(board: &Board, row: usize, column: usize, size: usize) -> bool {
    board.free_rows[row] && board.free_maxs[column + row] && board.free_mins[column + size - 1 - row]
}

fn set_row_column(board: &mut Board, row: usize, column: usize, size: usize, free: bool) {
    board.free_rows[row] = free;
    board.free_maxs[column + row] = free;
    board.free_mins[column + size - 1 - row] = free;
}

fn place_queen(board: &mut Board, column: usize, size: usize) -> bool {
    for row in 0..size {
        if get_row_column(board, row, column, size) {
            board.queen_rows[row] = column as i32;
            set_row_column(board, row, column, size, false);
            if column + 1 == size {
                return true;
            }
            if place_queen(board, column + 1, size) {
                return true;
            }
            set_row_column(board, row, column, size, true);
        }
    }
    false
}

fn solve(size: usize) -> bool {
    let mut board = Board {
        free_rows: [true; 12],
        free_maxs: [true; 24],
        free_mins: [true; 24],
        queen_rows: [-1; 12],
    };
    // Keep each reset, solve, and written queen_rows array observable at the boundary.
    let result = place_queen(black_box(&mut board), 0, size);
    black_box(&board);
    if !result {
        return false;
    }
    let mut cols_sum = 0i32;
    for row in 0..size {
        if board.queen_rows[row] < 0 {
            return false;
        }
        cols_sum += board.queen_rows[row];
    }
    cols_sum == (size * (size - 1) / 2) as i32
}

#[unsafe(no_mangle)]
pub extern "C" fn awfy_kernel(size: u32) -> u64 {
    let mut result = true;
    for _ in 0..10 {
        result = result && solve(size as usize);
    }
    u64::from(result)
}
