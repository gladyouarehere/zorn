//! ticks: 2
//! expect-state: {"parsed":42,"errors":3,"words":5,"owned_sum":37,"released":2,"stored":9,"retagged":7}
// Data-carrying variants (DESIGN.md §10.6.3): construction, binders, V(_), nested struct payloads,
// Copy payload enums in Option and Arena, owned payloads moved by a consuming match and destroyed.
// The state holds only scalars, so this case does not depend on payload-enum reflection.

enum ParseResult {
    Ok(i64),
    Err(usize),
}

struct Span {
    start: usize,
    len: usize,
}

enum Token {
    Number(i64),
    Word(Span),
    End,
}

enum Owned {
    Empty,
    Values(Arena<i64>),
    Count(u32),
}

fn parse_digits(text: [u8; 3]) -> ParseResult {
    let mut value: i64 = 0;
    for i in 0usize..3 {
        let c = text[i];
        if c < 48u8 || c > 57u8 {
            return ParseResult::Err(i);
        }
        value = value * 10 + cast<i64>(c) - 48;
    }
    return ParseResult::Ok(value);
}

fn value_or_error(r: ParseResult) -> i64 {
    match r {
        ParseResult::Ok(n) => { return n; },
        ParseResult::Err(at) => { return 0 - 1 - cast<i64>(at); },
    }
}

fn token_len(t: Token) -> usize {
    match t {
        Token::Number(_) => { return 1; },
        Token::Word(span) => { return span.len; },
        Token::End => { return 0; },
    }
}

fn fill(n: i64) -> Owned {
    let mut values: Arena<i64> = arena_new();
    for i in 0i64..n {
        arena_alloc(inout values, i + 10);
    }
    return Owned::Values(move values);
}

fn sum(move o: Owned) -> i64 {
    match move o {
        Owned::Values(values) => {
            let mut total: i64 = 0;
            for h in handles(in values) {
                total += values[h];
            }
            return total;
        },
        Owned::Count(c) => { return cast<i64>(c); },
        Owned::Empty => { return 0; },
    }
}

fn release(move o: Owned) -> i64 {
    match move o {
        Owned::Values(_) => { return 1; },
        _ => { return 0; },
    }
}

fn is_values(in o: Owned) -> bool {
    match o {
        Owned::Values(_) => { return true; },
        Owned::Empty => { return false; },
        Owned::Count(_) => { return false; },
    }
}

struct State {
    parsed: i64,
    errors: i64,
    words: usize,
    owned_sum: i64,
    released: i64,
    stored: i64,
    retagged: i64,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State { parsed: 0, errors: 0, words: 0, owned_sum: 0, released: 0, stored: 0, retagged: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.parsed = value_or_error(parse_digits([52u8, 50u8, 32u8]));
    if s.parsed < 0 {
        s.errors = 0 - s.parsed;
        s.parsed = value_or_error(parse_digits([48u8, 52u8, 50u8]));
    }
    let word = Token::Word(Span { start: 2, len: 4 });
    let mut tokens: Arena<Token> = arena_new();
    let h = arena_alloc(inout tokens, word);
    arena_alloc(inout tokens, Token::Number(7));
    match arena_get(in tokens, h) {
        Some(t) => { s.words = token_len(t) + token_len(Token::End) + token_len(Token::Number(1)); },
        None => {},
    }
    let maybe: Option<ParseResult> = Some(ParseResult::Ok(9));
    s.stored = value_or_error(unwrap(maybe));
    s.owned_sum = sum(fill(3)) + sum(Owned::Count(4u32));
    s.released += release(fill(2)) + release(Owned::Empty);
    let mut keep = fill(1);
    if is_values(in keep) {
        keep = Owned::Count(7u32);
    }
    match keep {
        Owned::Count(c) => { s.retagged = cast<i64>(c); },
        _ => {},
    }
}
