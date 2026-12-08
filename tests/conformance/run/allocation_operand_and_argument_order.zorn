//! ticks: 1
//! expect-state: {"operand_value":12,"argument_value":34,"order":[11,22,33,44]}

fn record(inout a: Arena<i32>, value: i32) -> i32 {
    arena_alloc(inout a, value);
    return cast<i32>(arena_len(in a));
}

fn pack(a: i32, b: i32) -> i32 {
    return a * 10 + b;
}

struct State {
    events: Arena<i32>,
    operand_value: i32,
    argument_value: i32,
    order: [i32; 4],
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { events: arena_new(), operand_value: 0, argument_value: 0, order: [0; 4] };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.operand_value = record(inout s.events, 11) * 10 + record(inout s.events, 22);
    s.argument_value = pack(record(inout s.events, 33), record(inout s.events, 44));
    let mut i: usize = 0;
    for h in handles(in s.events) {
        s.order[i] = s.events[h];
        i += 1;
    }
}
