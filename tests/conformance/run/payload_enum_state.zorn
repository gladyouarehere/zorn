//! ticks: 2
//! expect-state: {"result":{"Ok":42},"empty":"Empty","job":{"Failed":{"code":3,"at":7}},"maybe":{"some":{"Err":2}},"owned":{"Count":5},"seen":2}
// Payload enums in the state are written as §8.7 JSON: a unit variant is its name, a payload variant
// an object with exactly one member (DESIGN.md §10.6.3). The owned variant is replaced every tick,
// which destroys the arena of the previous value.

enum ParseResult {
    Ok(i64),
    Err(usize),
    Empty,
}

struct Failure {
    code: u32,
    at: usize,
}

enum Job {
    Waiting,
    Running(u64),
    Failed(Failure),
}

enum Owned {
    Values(Arena<i64>),
    Count(u32),
}

struct State {
    result: ParseResult,
    empty: ParseResult,
    job: Job,
    maybe: Option<ParseResult>,
    owned: Owned,
    seen: i64,
}

cell counter {
    state: State;
    caps: [];
}

fn values() -> Owned {
    let mut a: Arena<i64> = arena_new();
    arena_alloc(inout a, 1);
    return Owned::Values(move a);
}

fn counter.init() -> State {
    return State { result: ParseResult::Err(0), empty: ParseResult::Empty, job: Job::Running(1u64),
        maybe: None, owned: values(), seen: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.result = ParseResult::Ok(42);
    s.job = Job::Failed(Failure { code: 3u32, at: 7 });
    s.maybe = Some(ParseResult::Err(2));
    match s.owned {
        Owned::Values(_) => { s.owned = Owned::Count(5u32); },
        Owned::Count(_) => { s.owned = values(); s.owned = Owned::Count(5u32); },
    }
    s.seen += 1;
}
