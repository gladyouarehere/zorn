//! ticks: 1
//! expect-state: {"original":[3,4],"sum":20,"changed":11}

fn replace(value: [i32; 2]) -> [i32; 2] {
    return [value[0] * 4, value[1] * 2];
}

fn sum(in values: [i32; 2]) -> i32 {
    return values[0] + values[1];
}

fn update(inout value: i32, copied: i32) -> void {
    value = 2 * copied + 1;
}

struct State {
    original: [i32; 2],
    sum: i32,
    changed: i32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { original: [3, 4], sum: 0, changed: 5 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.sum = sum(in replace(s.original));
    update(inout s.changed, s.changed);
}
