struct S { a: u64, b: i8 }
cell c { state: S; caps: []; }
fn c.init() -> S { return S { a: 18446744073709551616, b: -129 }; }
fn c.step(inout s: S, dt: f64) -> void { s.a = 340282366920938463463374607431768211456; }
