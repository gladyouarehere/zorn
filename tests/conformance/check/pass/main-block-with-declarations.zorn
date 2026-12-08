//! expect: ok
// The main block may call functions declared before or after it; their own caps bound their
// effects, and the block's requested capabilities are those of its direct calls.
fn greet(times: u32) caps [stdout] -> void {
    for i in 0u32..times {
        println("hello");
    }
}

let n = double(2u32);
assert n == 4u32;
greet(n);
if n > 3u32 {
    return;
}
println("unreachable at run time");

fn double(x: u32) -> u32 {
    return x * 2u32;
}
