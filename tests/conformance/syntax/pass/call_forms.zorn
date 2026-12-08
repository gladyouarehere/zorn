//! expect: ok
fn callers(inout x: i64, move owned: Arena<i64>) -> void {
    empty();
    counter.consume(x, in (x + 1), inout x, move owned,);
}
