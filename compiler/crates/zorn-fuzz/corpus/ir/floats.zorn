struct S { a: f32, b: f64 }
cell c { state: S; caps: []; }
fn c.init() -> S { return S { a: 1.00000001, b: 1e308 }; }
fn c.step(inout s: S, dt: f64) -> void { s.b = s.b * 0.1; }
