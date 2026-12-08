//! ticks: 1
//! step-deadline-ms: 50
//! expect-status: parked
//! expect-trap: TRAP_DEADLINE in counter.step
//! expect-state: {"entered":true}

// A very long recognized non-unit-stride while still cooperatively polls for deadlines.
struct State { entered: bool, count: u64 }
cell counter { state: State; caps: []; }
fn counter.init() -> State { return State { entered: false, count: 0 }; }
fn counter.step(inout s: State, dt: f64) -> void {
    s.entered = true;
    let mut k: u64 = 0;
    let bound: u64 = 18446744073709551615;
    let stride: u64 = 2;
    while k < bound {
        s.count = wrapping_add(s.count, 1);
        k = k + stride;
    }
}
