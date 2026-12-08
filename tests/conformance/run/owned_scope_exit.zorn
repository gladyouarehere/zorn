//! ticks: 1
//! expect-state: {"total":76,"surviving_value":41}

fn make_arena(value: i32) -> Arena<i32> {
    let mut a: Arena<i32> = arena_new();
    arena_alloc(inout a, value);
    return move a;
}

fn sum(in a: Arena<i32>) -> i32 {
    for h in handles(in a) {
        return a[h];
    }
    return 0;
}

fn early_return(value: i32) -> i32 {
    let local = make_arena(value);
    return sum(in local);
}

struct State {
    carried: Arena<i32>,
    total: i32,
    surviving_value: i32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { carried: make_arena(2), total: 0, surviving_value: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    for i in 0i32..3 {
        let local = make_arena(10 + i);
        if i == 0 {
            continue;
        }
        s.total += sum(in local);
        if i == 2 {
            break;
        }
    }
    if s.total > 0 {
        let local = make_arena(15);
        s.total += sum(in local);
    }
    s.total += early_return(38);
    s.carried = make_arena(41);
    s.surviving_value = sum(in s.carried);
}
