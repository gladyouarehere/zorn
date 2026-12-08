//! expect: ok
// Top-level statements form the main block (DESIGN.md §10.6.1).
fn greet() caps [stdout] -> void {
    println("hi");
}

let n = 3; // trailing comment stays on its statement
// a leading comment attaches to the next statement
if n > 2 {
    greet();
}
println("Hello, world!");

/// A declaration may follow the main block.
struct Unused {
    x: u8,
}
