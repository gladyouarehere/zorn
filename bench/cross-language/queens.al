// Port of Are We Fast Yet's Queens benchmark (MIT, see AWFY-LICENSE.md).
struct Board {
    free_rows: [bool; 8],
    free_maxs: [bool; 16],
    free_mins: [bool; 16],
    queen_rows: [i32; 8],
}

struct State {
    checksum: u64,
}

cell queens {
    state: State;
    caps: [];
}

fn get_row_column(in board: Board, row: usize, column: usize) -> bool {
    return board.free_rows[row] && board.free_maxs[column + row] && board.free_mins[column + 7 - row];
}

fn set_row_column(inout board: Board, row: usize, column: usize, free: bool) -> void {
    board.free_rows[row] = free;
    board.free_maxs[column + row] = free;
    board.free_mins[column + 7 - row] = free;
}

fn place_queen(inout board: Board, column: usize) -> bool {
    for row in 0usize..8usize {
        if get_row_column(in board, row, column) {
            board.queen_rows[row] = cast<i32>(column);
            set_row_column(inout board, row, column, false);
            if column == 7 {
                return true;
            }
            if place_queen(inout board, column + 1) {
                return true;
            }
            set_row_column(inout board, row, column, true);
        }
    }
    return false;
}

fn solve() -> bool {
    let mut board: Board = Board {
        free_rows: [true; 8],
        free_maxs: [true; 16],
        free_mins: [true; 16],
        queen_rows: [-1; 8],
    };
    if !place_queen(inout board, 0) {
        return false;
    }
    // Observe every written queen_rows entry so no optimizer can drop those stores.
    let mut cols_sum: i32 = 0;
    for row in 0usize..8usize {
        if board.queen_rows[row] < 0 {
            return false;
        }
        cols_sum += board.queen_rows[row];
    }
    return cols_sum == 28;
}

fn queens.init() -> State {
    return State { checksum: 0 };
}

fn queens.step(inout state: State, _dt: f64) -> void {
    let mut result: bool = true;
    for _run in 0usize..10usize {
        result = result && solve();
    }
    if result {
        state.checksum = 1;
    } else {
        state.checksum = 0;
    }
}
