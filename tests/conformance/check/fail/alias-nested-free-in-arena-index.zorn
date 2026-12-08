//! expect: E_ALIAS_CONFLICT @ 17:41

struct Entries {
    ents: Arena<i64>,
}

fn set(inout value: i64, ok: bool) -> void {
    value = cast<i64>(ok);
}

fn pick(h: Handle<i64>, result: bool) -> Handle<i64> {
    assert !result;
    return h;
}

fn check(inout s: Entries, h: Handle<i64>) -> void {
    set(inout s.ents[pick(h, arena_free(inout s.ents, h))], true);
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
