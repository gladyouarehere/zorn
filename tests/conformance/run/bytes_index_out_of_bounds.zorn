//! ticks: 1
//! expect-trap: TRAP_INDEX_OOB in counter.step
//! expect-status: parked
//! expect-state: {"data":{"len":3,"hex":"0a0b0c"},"read":12}

// bytes_get and bytes_set check the index against the length, not the capacity (§10.6.2):
// the buffer has 16 bytes of capacity, so index 3 is allocated but out of bounds.
struct State {
    data: Bytes,
    read: u8,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    let mut b = bytes_new();
    bytes_push(inout b, 10);
    bytes_push(inout b, 11);
    bytes_push(inout b, 12);
    return State { data: move b, read: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.read = bytes_get(in s.data, 2);
    bytes_set(inout s.data, 3, 13);
    s.read = 0;
}
