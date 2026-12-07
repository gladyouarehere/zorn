//! ticks: 1
//! expect-state: {"up":4097,"down":4100,"empty":0,"changed":6}

// Dynamic non-unit strides in both directions cross the 4096-iteration boundary.
// A changing bound is not a counted while and retains its ordinary while semantics.
struct State { up: u32, down: u32, empty: u32, changed: u32 }
cell counter { state: State; caps: []; }
fn counter.init() -> State { return State { up: 0, down: 0, empty: 0, changed: 0 }; }
fn counter.step(inout s: State, dt: f64) -> void {
    let mut k: i32 = 0;
    let limit: i32 = 8192;
    let stride: i32 = 2;
    while k <= limit {
        s.up += 1;
        k = k + stride;
    }
    let mut d: u32 = 12300;
    let low: u32 = 3;
    let step: u32 = 3;
    while d >= low {
        s.down += 1;
        d -= step;
    }
    let mut x: i32 = 9;
    while x < 3 {
        s.empty += 1;
        x += 2;
    }
    let mut a: i32 = 0;
    let mut changing: i32 = 5;
    while a <= changing {
        s.changed += 1;
        changing += 1;
        a += 2;
    }
}
