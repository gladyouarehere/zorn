//! expect: ok
// Data-carrying variants (DESIGN.md §10.6.3): construction, exhaustive matching with binders and
// V(_), nested struct payloads, Copy payload enums in Option and Arena, and a consuming match.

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

fn parse_digit(c: u8) -> ParseResult {
    if c < 48u8 || c > 57u8 {
        return ParseResult::Err(0);
    }
    return ParseResult::Ok(cast<i64>(c) - 48);
}

fn describe(r: ParseResult) -> i64 {
    match r {
        ParseResult::Ok(n) => { return n; },
        ParseResult::Err(at) => { return 0 - cast<i64>(at); },
    }
}

fn token_len(t: Token) -> usize {
    match t {
        Token::Number(_) => { return 1; },
        Token::Word(span) => { return span.len; },
        Token::End => { return 0; },
    }
}

fn first_token(in tokens: Arena<Token>, h: Handle<Token>) -> Option<Token> {
    return arena_get(in tokens, h);
}

fn consume(move o: Owned) -> u32 {
    match move o {
        Owned::Values(values) => {
            let n = cast<u32>(arena_len(in values));
            return n;
        },
        Owned::Count(c) => { return c; },
        Owned::Empty => { return 0; },
    }
}

fn inspect(in o: Owned) -> bool {
    match o {
        Owned::Values(_) => { return true; },
        _ => { return false; },
    }
}

struct State {
    last: ParseResult,
    token: Option<Token>,
    tokens: Arena<Token>,
    owned: Owned,
    total: i64,
}

cell c {
    state: State;
    caps: [];
}

fn c.init() -> State {
    let mut tokens: Arena<Token> = arena_new();
    let word = Token::Word(Span { start: 0, len: 3 });
    let h = arena_alloc(inout tokens, word);
    let token = first_token(in tokens, h);
    let values: Arena<i64> = arena_new();
    return State { last: parse_digit(52u8), token: token, tokens: move tokens, owned: Owned::Values(move values), total: 0 };
}

fn c.step(inout s: State, dt: f64) -> void {
    s.total += describe(s.last);
    s.last = ParseResult::Err(cast<usize>(s.total));
    if inspect(in s.owned) {
        s.owned = Owned::Count(7u32);
    }
    let fresh = Owned::Empty;
    s.total += cast<i64>(consume(move fresh));
    match s.token {
        Some(t) => { s.total += cast<i64>(token_len(t)); },
        None => {},
    }
}
