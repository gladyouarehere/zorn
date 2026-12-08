//! expect: E_ALIAS_CONFLICT @ 7:37

fn read_after(in value: usize, i: usize) -> usize {
    return value + i;
}
fn invalid(inout s: Seq<usize>) -> usize {
    return read_after(in s[0], take(inout s));
}
fn take(inout s: Seq<usize>) -> usize {
    return seq_remove(inout s, 0);
}

println("queue");
