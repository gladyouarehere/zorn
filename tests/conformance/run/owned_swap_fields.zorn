//! ticks: 1
//! expect-state: {"left_value":29,"right_value":17}

struct Bin {
    values: Arena<i32>,
    selected: Handle<i32>,
}

fn bin(value: i32) -> Bin {
    let mut values: Arena<i32> = arena_new();
    let selected = arena_alloc(inout values, value);
    return Bin { values: move values, selected: selected };
}

struct State {
    left: Bin,
    right: Bin,
    left_value: i32,
    right_value: i32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { left: bin(17), right: bin(29), left_value: 0, right_value: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    swap(inout s.left, inout s.right);
    s.left_value = s.left.values[s.left.selected];
    s.right_value = s.right.values[s.right.selected];
}
