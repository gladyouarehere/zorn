//! expect: ok

enum Mode { Ready }

struct Item {
    modes: [Option<Mode>; 2],
}

fn add(inout arena: Arena<Item>, x: Item) -> Handle<Item> {
    let copy = x;
    return arena_alloc(inout arena, copy);
}

struct State {
    n: i64,
}

cell c {
    state: State;
    caps: [];
}

fn c.init() -> State {
    return State { n: 0 };
}

fn c.step(inout s: State, dt: f64) -> void {
    s.n = cast<i64>(dt);
}
