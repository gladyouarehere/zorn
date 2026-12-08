//! ticks: 1
//! expect-state: {"signed":3,"unsigned":2,"narrow":3,"wide_step":2}

// Chunk endpoints cannot overflow at signed/unsigned limits or for narrow types.
struct State { signed: u32, unsigned: u32, narrow: u32, wide_step: u32 }
cell counter { state: State; caps: []; }
fn counter.init() -> State { return State { signed: 0, unsigned: 0, narrow: 0, wide_step: 0 }; }
fn counter.step(inout s: State, dt: f64) -> void {
    let mut lo: i64 = -9223372036854775807 - 1;
    let bound: i64 = -9223372036854775804;
    let stride: i64 = 2;
    while lo <= bound {
        s.signed += 1;
        lo += stride;
    }
    let mut hi: u64 = 18446744073709551610;
    let end: u64 = 18446744073709551613;
    let step: u64 = 2;
    while hi < end {
        s.unsigned += 1;
        hi += step;
    }
    let mut small: i8 = 120;
    let top: i8 = 124;
    while small <= top {
        s.narrow += 1;
        small += 2;
    }
    let mut far: i64 = -9223372036854775807 - 1;
    let far_end: i64 = 9223372036854775806;
    let far_step: i64 = 9223372036854775807;
    while far < far_end {
        s.wide_step += 1;
        far += far_step;
    }
}
