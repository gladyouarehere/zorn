//! ticks: 1
//! expect-status: parked
//! expect-trap: TRAP_INDEX_OOB in counter.step
//! expect-state: {"flags":[false,true]}

// A non-unit stride does not remove a dynamic array bounds check.
struct State { flags: [bool; 2] }
cell counter { state: State; caps: []; }
fn counter.init() -> State { return State { flags: [true; 2] }; }
fn counter.step(inout s: State, dt: f64) -> void {
    let mut k: i32 = 0;
    let bound: i32 = 10;
    let stride: i32 = 2;
    while k <= bound {
        s.flags[cast<usize>(k)] = false;
        k = k + stride;
    }
}
