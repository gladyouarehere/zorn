// Port of Are We Fast Yet's Queens benchmark (MIT, see AWFY-LICENSE.md).
struct Board {
    free_rows: [bool; 12],
    free_maxs: [bool; 24],
    free_mins: [bool; 24],
    queen_rows: [i32; 12],
}

struct State {
    checksum: u64,
    size: u32,
}

cell queens {
    state: State;
    caps: [];
    invariant: state.size > 0 && state.size <= 12;
}

fn get_row_column(in board: Board, row: usize, column: usize, size: usize) -> bool {
    return board.free_rows[row] && board.free_maxs[column + row] && board.free_mins[column + size - 1 - row];
}

fn set_row_column(inout board: Board, row: usize, column: usize, size: usize, free: bool) -> void {
    board.free_rows[row] = free;
    board.free_maxs[column + row] = free;
    board.free_mins[column + size - 1 - row] = free;
}

fn place_queen(inout board: Board, column: usize, size: usize) -> bool {
    for row in 0usize..size {
        if get_row_column(in board, row, column, size) {
            board.queen_rows[row] = cast<i32>(column);
            set_row_column(inout board, row, column, size, false);
            if column + 1 == size {
                return true;
            }
            if place_queen(inout board, column + 1, size) {
                return true;
            }
            set_row_column(inout board, row, column, size, true);
        }
    }
    return false;
}

fn solve(size: usize) -> bool {
    let mut board: Board = Board {
        free_rows: [true; _],
        free_maxs: [true; _],
        free_mins: [true; _],
        queen_rows: [-1; _],
    };
    if !place_queen(inout board, 0, size) {
        return false;
    }
    // Observe every written queen_rows entry so no optimizer can drop those stores.
    let mut cols_sum: i32 = 0;
    for row in 0usize..size {
        if board.queen_rows[row] < 0 {
            return false;
        }
        cols_sum += board.queen_rows[row];
    }
    return cols_sum == cast<i32>(size * (size - 1) / 2);
}

fn queens.init() -> State {
    return State { checksum: 0, size: 8 };
}

fn queens.step(inout state: State, _dt: f64) -> void {
    let mut result: bool = true;
    for _run in 0usize..10usize {
        result = result && solve(cast<usize>(state.size));
    }
    if result {
        state.checksum = 1;
    } else {
        state.checksum = 0;
    }
}
