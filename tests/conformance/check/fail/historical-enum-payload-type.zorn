//! expect: E_MIGRATE_ONLY_SYNTAX @ 4:25

struct State { n: i64 }
enum Wrapper { Old(State#1234abcd) }

cell counter { state: State; }
fn counter.init() -> State { return State { n: 0 }; }
fn counter.step(inout s: State, dt: f64) -> void {}
