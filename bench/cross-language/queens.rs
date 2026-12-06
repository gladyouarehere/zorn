// Port of Are We Fast Yet's Queens benchmark (MIT, see AWFY-LICENSE.md).
use std::hint::black_box;

struct Board {
    free_rows: [bool; 8],
    free_maxs: [bool; 16],
    free_mins: [bool; 16],
    queen_rows: [i32; 8],
}

fn get_row_column(board: &Board, row: usize, column: usize) -> bool {
    board.free_rows[row] && board.free_maxs[column + row] && board.free_mins[column + 7 - row]
}

fn set_row_column(board: &mut Board, row: usize, column: usize, free: bool) {
    board.free_rows[row] = free;
    board.free_maxs[column + row] = free;
    board.free_mins[column + 7 - row] = free;
}

fn place_queen(board: &mut Board, column: usize) -> bool {
    for row in 0..8 {
        if get_row_column(board, row, column) {
            board.queen_rows[row] = column as i32;
            set_row_column(board, row, column, false);
            if column == 7 {
                return true;
            }
            if place_queen(board, column + 1) {
                return true;
            }
            set_row_column(board, row, column, true);
        }
    }
    false
}

fn solve() -> bool {
    let mut board = Board {
        free_rows: [true; 8],
        free_maxs: [true; 16],
        free_mins: [true; 16],
        queen_rows: [-1; 8],
    };
    // Keep each reset, solve, and written queen_rows array observable at the boundary.
    let result = place_queen(black_box(&mut board), 0);
    black_box(&board);
    if !result {
        return false;
    }
    let mut cols_sum = 0i32;
    for row in 0..8 {
        if board.queen_rows[row] < 0 {
            return false;
        }
        cols_sum += board.queen_rows[row];
    }
    cols_sum == 28
}

#[unsafe(no_mangle)]
pub extern "C" fn awfy_kernel(_size: u32) -> u64 {
    let mut result = true;
    for _ in 0..10 {
        result = result && solve();
    }
    u64::from(result)
}
