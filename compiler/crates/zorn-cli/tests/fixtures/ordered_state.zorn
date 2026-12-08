/// Struct fields declared out of lexical order: typed JSON keeps declaration order (DESIGN.md §8.7).
struct Inner {
    zeta: i64,
    alpha: bool,
    mid: u8,
}

struct OrderedState {
    zulu: i64,
    inner: Inner,
    beta: [Inner; 2],
    alpha: Option<Inner>,
}

cell ordered {
    state: OrderedState;
    caps: [];
}

fn ordered.init() -> OrderedState {
    let a = Inner { zeta: 1, alpha: true, mid: 2 };
    let b = Inner { zeta: 3, alpha: false, mid: 4 };
    return OrderedState { zulu: 9, inner: a, beta: [a, b], alpha: Some(b) };
}

fn ordered.step(inout s: OrderedState, dt: f64) -> void {
    s.zulu += 1;
}

fn ordered.pair(in s: OrderedState) -> Inner {
    return s.inner;
}
