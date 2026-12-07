struct S { a: [u8; 18446744073709551615] }
cell c { state: S; caps: []; }
fn c.init() -> S { return S { a: [0u8; 18446744073709551615] }; }
fn c.step(inout s: S, dt: f64) -> void {}
