//! ticks: 2
//! expect-state: {"data":{"len":36,"hex":"000102030405060708090001020304050600000102030405060708090001020304050600"},"first":0,"last":0,"len":36,"cleared":0}

// Bytes (DESIGN.md §10.6.2): zero is an ordinary byte, pushes cross the capacity steps 16 and
// 32, a cleared buffer keeps accepting pushes, and set overwrites in place.
struct State {
    data: Bytes,
    first: u8,
    last: u8,
    len: usize,
    cleared: usize,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { data: bytes_new(), first: 9, last: 9, len: 0, cleared: 99 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    let mut scratch = bytes_new();
    bytes_push(inout scratch, 7);
    bytes_clear(inout scratch);
    s.cleared = bytes_len(in scratch);
    for i in 0..18u64 {
        bytes_push(inout s.data, truncate<u8>(i % 10));
    }
    let n = bytes_len(in s.data);
    bytes_set(inout s.data, n - 1, 0);
    s.first = bytes_get(in s.data, 0);
    s.last = bytes_get(in s.data, n - 1);
    s.len = n;
}
