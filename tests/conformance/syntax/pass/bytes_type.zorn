//! expect: ok
struct Frame {
    payload: Bytes,
    history: [Bytes; 2],
}

fn grow(inout b: Bytes, move extra: Bytes, in view: Bytes) -> Bytes {
    bytes_push(inout b, 0x00);
    return move extra;
}
