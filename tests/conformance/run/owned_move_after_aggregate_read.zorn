//! ticks: 1
//! expect-state: {"projected":3417,"element":5610,"nested":5611}

struct Pair {
    left: i32,
    right: i32,
}

struct Holder {
    tag: i32,
    data: Arena<Pair>,
}

fn drain(move h: Holder, k: Handle<Pair>) -> i32 {
    h.data[k].left = 9;
    h.data[k].right = 9;
    return cast<i32>(arena_len(in h.data)) + h.tag;
}

fn drain_arena(move a: Arena<Pair>, k: Handle<Pair>) -> i32 {
    a[k] = Pair { left: 9, right: 9 };
    return cast<i32>(arena_len(in a)) + 8;
}

fn combine(p: Pair, n: i32) -> i32 {
    return p.left * 1000 + p.right * 100 + n;
}

fn through_holder(move h: Holder, k: Handle<Pair>) -> i32 {
    return combine(h.data[k], drain(move h, k));
}

fn through_arena(move a: Arena<Pair>, k: Handle<Pair>) -> i32 {
    return combine(a[k], drain_arena(move a, k));
}

fn through_operand(move a: Arena<Pair>, k: Handle<Pair>) -> i32 {
    return combine(a[k], 1 + drain_arena(move a, k));
}

struct State {
    projected: i32,
    element: i32,
    nested: i32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { projected: 0, element: 0, nested: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    let mut h = Holder { tag: 16, data: arena_new() };
    let k = arena_alloc(inout h.data, Pair { left: 3, right: 4 });
    s.projected = through_holder(move h, k);
    let mut a: Arena<Pair> = arena_new();
    arena_alloc(inout a, Pair { left: 1, right: 1 });
    let j = arena_alloc(inout a, Pair { left: 5, right: 6 });
    s.element = through_arena(move a, j);
    let mut b: Arena<Pair> = arena_new();
    arena_alloc(inout b, Pair { left: 1, right: 1 });
    let m = arena_alloc(inout b, Pair { left: 5, right: 6 });
    s.nested = through_operand(move b, m);
}
