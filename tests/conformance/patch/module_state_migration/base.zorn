pub struct model::Counter { value: i64 }
pub struct model::State { total: i64 }
pub fn math::next(n: i64) -> i64 { return n + 1; }

cell counter { state: model::Counter; }
fn counter.init() -> model::Counter { return model::Counter { value: 21 }; }
fn counter.step(inout s: model::Counter, dt: f64) -> void {}
