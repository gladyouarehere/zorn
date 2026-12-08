//! expect: E_EXIT_OUTSIDE_MAIN @ 16:5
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
    exit(0);
}
