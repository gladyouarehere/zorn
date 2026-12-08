//! ticks: 1
//! expect-state: {"values":[10,25,30],"allocations":2,"first_value":5,"second_value":13}

fn produce(inout a: Arena<i32>) -> i32 {
    arena_alloc(inout a, 5);
    return 5;
}

fn pick(inout a: Arena<i32>) -> usize {
    let index = arena_len(in a);
    arena_alloc(inout a, 13);
    return index;
}

struct State {
    events: Arena<i32>,
    values: [i32; 3],
    allocations: usize,
    first_value: i32,
    second_value: i32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { events: arena_new(), values: [10, 20, 30], allocations: 0, first_value: 0, second_value: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.values[pick(inout s.events)] += produce(inout s.events);
    s.allocations = arena_len(in s.events);
    let mut i: usize = 0;
    for h in handles(in s.events) {
        if i == 0 {
            s.first_value = s.events[h];
        } else {
            s.second_value = s.events[h];
        }
        i += 1;
    }
}
