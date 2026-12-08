//! expect: E_IMPURE_INVARIANT @ 10:16
//! expect: E_TYPE_MISMATCH @ 10:16
struct S {
    n: i64,
}

cell c {
    state: S;
    caps: [stdout];
    invariant: println("x");
}

fn c.init() -> S {
    return S { n: 0 };
}

fn c.step(inout s: S, dt: f64) -> void {
    s.n = s.n + 1;
}
