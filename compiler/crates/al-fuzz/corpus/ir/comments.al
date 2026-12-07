/// doc é
struct S { a: i64 } // trailing
// cell comment
cell c { state: S; caps: []; }
fn c.init() -> S { return S { a: 0x2A }; }
// before step
fn c.step(inout s: S, dt: f64) -> void { s.a = s.a +% 1; }
// footer
