//! ticks: 1
//! expect-state: {"total":11,"index":5}

struct State {
    total: i32,
    index: i32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { total: 0, index: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    while s.index < 8 {
        s.index += 1;
        if s.index == 2 {
            continue;
        } else if s.index == 5 {
            break;
        }
        s.total += s.index;
    }
    for i in 0i32..5 {
        if i == 0 {
            continue;
        }
        if i == 3 {
            break;
        }
        s.total += i;
    }
}
