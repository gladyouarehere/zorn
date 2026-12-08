//! ticks: 1
//! expect-state: {"exact":4096,"one_more":4097,"dyn_exact":4096,"dyn_one_more":4097,"two_chunks":8193,"narrow":255,"narrow_sum":-255,"wide":65535,"top":6807,"bottom":6808,"utop":6000,"skipped":8991,"limit":6,"fixed_bound":3}

// A counted loop runs at most K = 4096 iterations between two polls (DESIGN.md §7.4): a loop
// with a constant trip count of at most K polls once before it starts, any other loop once per
// chunk of at most K iterations. Neither may change the iterations: exactly K and K + 1 with
// constant and with run-time bounds, several chunks, 8-bit and 16-bit full ranges, ranges at both
// ends of i64 and at the top of u64, `continue` and `break` across chunk boundaries, and a bound
// evaluated once although the body changes its place (§4.7).

struct State {
    exact: u32,
    one_more: u32,
    dyn_exact: u32,
    dyn_one_more: u32,
    two_chunks: u32,
    narrow: i32,
    narrow_sum: i32,
    wide: u32,
    top: u32,
    bottom: u32,
    utop: u32,
    skipped: u32,
    limit: u32,
    fixed_bound: u32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { exact: 0, one_more: 0, dyn_exact: 0, dyn_one_more: 0, two_chunks: 0, narrow: 0,
        narrow_sum: 0, wide: 0, top: 0, bottom: 0, utop: 0, skipped: 0, limit: 3, fixed_bound: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    for _i in 0u32..4096 {
        s.exact += 1;
    }
    for _i in 0usize..4097 {
        s.one_more += 1;
    }
    for _i in s.limit - 3..s.limit + 4093 {
        s.dyn_exact += 1;
    }
    for _i in s.limit - 3..s.limit + 4094 {
        s.dyn_one_more += 1;
    }
    for _i in 7u64..8200 {
        s.two_chunks += 1;
    }
    for i in -128i8..127 {
        s.narrow += 1;
        s.narrow_sum += cast<i32>(i);
    }
    for _i in 0u16..65535 {
        s.wide += 1;
    }
    for _i in 9223372036854769000i64..9223372036854775807 {
        s.top += 1;
    }
    for _i in -9223372036854775807i64 - 1..-9223372036854769000 {
        s.bottom += 1;
    }
    for _i in 18446744073709545615u64..18446744073709551615 {
        s.utop += 1;
    }
    for i in 0u32..20000 {
        if i % 1000 == 999 {
            continue;
        }
        if i == 9000 {
            break;
        }
        s.skipped += 1;
    }
    for _i in 0u32..s.limit {
        s.limit += 1;
        s.fixed_bound += 1;
    }
}
