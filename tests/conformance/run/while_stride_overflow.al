//! ticks: 1
//! expect-status: parked
//! expect-trap: TRAP_INT_OVERFLOW in counter.step
//! expect-state: {"count":1}

// The checked update after the last in-range iteration must still trap.
struct State { count: u32 }
cell counter { state: State; caps: []; }
fn counter.init() -> State { return State { count: 0 }; }
fn counter.step(inout s: State, dt: f64) -> void {
    let mut k: i32 = 2147483646;
    let bound: i32 = 2147483647;
    let stride: i32 = 2;
    while k <= bound {
        s.count += 1;
        k = k + stride;
    }
}
