//! expect: ok
// A run-once tool reads its arguments as byte buffers and ends with an exit status (§10.6.5).
// A helper that reads arguments declares caps [args]; the main block requests the union of
// the capabilities of its direct calls (here args and stdout) and is the only body that exits.
fn empty_count() caps [args] -> usize {
    let mut empty: usize = 0;
    for i in 0..arg_count() {
        let a = arg(i);
        if bytes_len(in a) == 0 {
            empty = empty + 1;
        }
    }
    return empty;
}

let n = arg_count();
if n == 0 {
    println("usage: tool ARG...");
    exit(2);
}
let mut i: usize = 0;
while i < n {
    let a = arg(i);
    if bytes_len(in a) > 255 {
        exit(3);
    }
    i = i + 1;
}
if empty_count() > 0 {
    exit(1);
}
return;
