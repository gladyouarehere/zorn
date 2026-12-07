struct S { é: i64 }
cell c { state: S; caps: []; }
fn c.init() -> S { return S { é: "ééé" }; }
fn c.step(inout s: S, dt: f64) -> void {}
