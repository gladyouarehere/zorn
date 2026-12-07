enum E { A(i64), B }
fn f(x: E) -> void {
    match x {
        E::A(n) => {},
        E
::B(y) => {},
    }
}
