//! expect: E_CELL_COUNT @ 8:6
println("hello");

struct S {
    n: i64,
}

cell c {
    state: S;
    caps: [];
}

fn c.init() -> S {
    return S { n: 0 };
}

fn c.step(inout s: S, dt: f64) -> void {
    s.n = s.n + 1;
}
