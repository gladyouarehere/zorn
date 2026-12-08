//! ticks: 1
//! expect-state: {"switch":37,"errno":6}

struct default {
    register: i32,
}

fn main(int: i32) -> i32 {
    return int;
}

fn printf(value: i32) -> i32 {
    return value * 2;
}

fn malloc(value: i32) -> i32 {
    return value + 1;
}

fn counter_step(switch: i32) -> i32 {
    return switch * 3;
}

struct State {
    switch: i32,
    errno: i32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { switch: 0, errno: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    let NULL = main(6);
    let t1_ = printf(NULL);
    let errno = (default { register: counter_step(t1_) }).register;
    s.switch = malloc(errno);
    s.errno = NULL;
}
