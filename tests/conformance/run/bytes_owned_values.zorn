//! ticks: 1
//! expect-state: {"pair":[{"len":0,"hex":""},{"len":2,"hex":"0102"}],"moved":{"len":3,"hex":"aabbcc"},"total":5}

// Byte buffers are owned values (§§5.2, 10.6.2): they move into fields and array elements,
// pass by move, in and inout, swap, and are destroyed when overwritten or out of scope.
struct State {
    pair: [Bytes; 2],
    moved: Bytes,
    total: usize,
}

cell counter {
    state: State;
    caps: [];
}

fn three(move b: Bytes) -> Bytes {
    let mut out = move b;
    bytes_push(inout out, 0xcc);
    return move out;
}

fn count(in b: Bytes) -> usize {
    return bytes_len(in b);
}

fn fill(inout b: Bytes, v: u8) -> void {
    bytes_push(inout b, v);
}

fn counter.init() -> State {
    return State { pair: [bytes_new(), bytes_new()], moved: bytes_new(), total: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    fill(inout s.pair[1], 1);
    fill(inout s.pair[1], 2);
    fill(inout s.pair[0], 0xff);
    swap(inout s.pair[0], inout s.moved);
    let mut b = bytes_new();
    bytes_push(inout b, 0xaa);
    bytes_push(inout b, 0xbb);
    s.moved = three(move b);
    s.total = count(in s.pair[0]) + count(in s.pair[1]) + count(in s.moved);
}
