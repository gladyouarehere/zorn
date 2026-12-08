/// Guard-cost workload `empty`: a step that does nothing, so a guarded call measures only the
/// fixed cost of one tick (guard arm and disarm, dispatch, entry check and poll).
struct S {
    unused: u64,
}

cell empty {
    state: S;
    caps: [];
}

fn empty.init() -> S {
    return S { unused: 0 };
}

fn empty.step(inout _s: S, _dt: f64) -> void {}
