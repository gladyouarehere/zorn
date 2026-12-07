//! ticks: 1
//! step-deadline-ms: 2000
//! expect-state: {"crc":755167117,"below":255,"exact":256,"above":257,"nested":56}

fn crc_table_entry() -> u32 {
    let mut table: [u32; 256] = [0; 256];
    for i in 0usize..256usize {
        let mut c = cast<u32>(i);
        for j in 0usize..8usize {
            if (c & 1u32) != 0 {
                c = (c >> 1u32) ^ 0xedb88320u32;
            } else {
                c = c >> 1u32;
            }
        }
        table[i] = c;
    }
    return table[255usize];
}

struct State { crc: u32, below: u32, exact: u32, above: u32, nested: u32 }
cell counter { state: State; caps: []; }

fn counter.init() -> State {
    return State { crc: 0, below: 0, exact: 0, above: 0, nested: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.crc = crc_table_entry();
    for i in 0usize..255usize { s.below += 1; }
    for i in 0usize..256usize { s.exact += 1; }
    for i in 0usize..257usize { s.above += 1; }
    for i in 0usize..8usize {
        for j in 0usize..9usize {
            if j == 0 { continue; }
            if j == 8 { break; }
            s.nested += 1;
        }
    }
}
