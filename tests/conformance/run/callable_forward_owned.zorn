//! ticks: 2
//! expect-state: {"op":{"target":"Replace","offset":7},"out":{"len":2,"hex":"2a07"}}

enum Target { Append, Replace }
struct Operation { target: Target, offset: u8 }
struct State { op: Operation, out: Bytes }

fn append(in op: Operation, move input: Bytes, inout out: Bytes) -> void {
    bytes_push(inout out, bytes_get(in input, 0usize) + op.offset);
}

fn replace_buffer(in op: Operation, move input: Bytes, inout out: Bytes) -> void {
    out = move input;
    bytes_push(inout out, op.offset);
}

fn apply(in op: Operation, move input: Bytes, inout out: Bytes) -> void dispatch op.target {
    Target::Append => append,
    Target::Replace => replace_buffer,
}

cell batch { state: State; caps: []; }
fn batch.init() -> State {
    return State { op: Operation { target: Target::Append, offset: 7u8 }, out: bytes_new() };
}
fn batch.step(inout s: State, dt: f64) -> void {
    let mut input = bytes_new();
    bytes_push(inout input, 42u8);
    apply(in s.op, move input, inout s.out);
    if s.op.target == Target::Append {
        assert bytes_get(in s.out, 0usize) == 49u8;
        s.op.target = Target::Replace;
    }
}
