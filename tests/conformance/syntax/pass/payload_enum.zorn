//! expect: ok
// Data-carrying variants (DESIGN.md §10.6.3): declaration, construction and payload patterns.
enum ParseResult {
    Ok(i64),
    Err(usize),
    Empty,
}

enum Job {
    Waiting,
    Running(Task),
    Failed([u8; 4]),
    Retried(Option<Handle<Task>>),
}

fn describe(r: ParseResult) -> i64 {
    let first = ParseResult::Ok(-1);
    let second = ParseResult::Err(cast<usize>(3));
    match r {
        ParseResult::Ok(n) => { return n; },
        ParseResult::Err(_) => { return 0; },
        ParseResult::Empty => { return 1; },
    }
}
