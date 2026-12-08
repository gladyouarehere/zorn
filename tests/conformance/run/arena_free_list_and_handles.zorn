//! ticks: 1
//! expect-state: {"first":{"some":{"index":1,"gen":3}},"second":{"some":{"index":0,"gen":3}},"third":{"some":{"index":2,"gen":1}},"values":[19,17],"again":false,"same":false,"count":3}

struct State {
    arena: Arena<i32>,
    first: Option<Handle<i32>>,
    second: Option<Handle<i32>>,
    third: Option<Handle<i32>>,
    values: [i32; 2],
    again: bool,
    same: bool,
    count: usize,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State {
        arena: arena_new(), first: None, second: None, third: None, values: [0; 2],
        again: true, same: true, count: 0,
    };
}

fn counter.step(inout s: State, dt: f64) -> void {
    let a = arena_alloc(inout s.arena, 11);
    let b = arena_alloc(inout s.arena, 13);
    let c = arena_alloc(inout s.arena, 15);
    assert arena_free(inout s.arena, a);
    assert arena_free(inout s.arena, b);
    s.again = arena_free(inout s.arena, b);
    let first = arena_alloc(inout s.arena, 17);
    let second = arena_alloc(inout s.arena, 19);
    s.same = first == b || second == a || first == second;
    assert first != b;
    assert c == c;
    s.first = Some(first);
    s.second = Some(second);
    s.third = Some(c);
    s.values[0] = unwrap(arena_get(in s.arena, second));
    s.values[1] = unwrap(arena_get(in s.arena, first));
    s.count = arena_len(in s.arena);
}
