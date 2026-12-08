//! ticks: 1
//! expect-state: {"empty":0,"single":-2,"reversed":0,"multiple":12,"trace":12}

fn bound(inout trace: i32, digit: i32, limit: i32) -> i32 {
    trace = trace * 10 + digit;
    return limit;
}

struct State {
    empty: i32,
    single: i32,
    reversed: i32,
    multiple: i32,
    trace: i32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { empty: 0, single: 0, reversed: 0, multiple: 0, trace: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    for i in 4i32..4 {
        s.empty += i;
    }
    for i in -2i32..-1 {
        s.single += i;
    }
    for i in 4i32..1 {
        s.reversed += i;
    }
    for i in bound(inout s.trace, 1, 3)..bound(inout s.trace, 2, 6) {
        s.multiple += i;
    }
}
