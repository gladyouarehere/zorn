use std::sync::Arc;

use crate::ast::{Comment, FloatLiteral, IntegerLiteral, Primitive, Radix};
use crate::diag::{Diagnostic, Fix, Span};
use serde_json::json;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenKind {
    Ident(String),
    Integer(IntegerLiteral),
    Float(FloatLiteral),
    String(String),
    Hash(String),
    Comment(Comment),
    Primitive(Primitive),
    Struct,
    Enum,
    Cell,
    Fn,
    Extern,
    Patch,
    Migrate,
    In,
    InOut,
    Move,
    Let,
    Mut,
    If,
    Else,
    While,
    For,
    Match,
    Return,
    Break,
    Continue,
    Assert,
    True,
    False,
    Cast,
    Truncate,
    Some,
    None,
    Void,
    UpdatePoint,
    Arena,
    Seq,
    Bytes,
    StringType,
    Handle,
    Option,
    Str,
    Underscore,
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Comma,
    Colon,
    Semicolon,
    Dot,
    DotDot,
    ColonColon,
    Arrow,
    FatArrow,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Amp,
    Pipe,
    Caret,
    Bang,
    Tilde,
    Shl,
    Shr,
    AndAnd,
    OrOr,
    Eq,
    EqEq,
    NotEq,
    Lt,
    Le,
    Gt,
    Ge,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    PercentEq,
    AmpEq,
    PipeEq,
    CaretEq,
    ShlEq,
    ShrEq,
    /// A malformed token, already described by a lexical diagnostic.
    Invalid,
    Eof,
}

pub fn lex(src: impl AsRef<[u8]>, file: &str) -> (Vec<Token>, Vec<Diagnostic>) {
    let file: Arc<str> = file.into();
    let bytes = src.as_ref();
    let src = match std::str::from_utf8(bytes) {
        Ok(src) => src,
        Err(err) => {
            let start = err.valid_up_to();
            let end = err.error_len().map_or(bytes.len(), |len| start + len);
            let prefix = &bytes[..start];
            let line = 1 + prefix.iter().filter(|&&b| b == b'\n').count();
            let col = 1 + prefix
                .iter()
                .rev()
                .take_while(|&&b| b != b'\n')
                .filter(|&&b| b & 0xc0 != 0x80)
                .count();
            let span = Span {
                file,
                start,
                end,
                line,
                col,
                end_line: line,
                end_col: col + 1,
            };
            return (
                Vec::new(),
                vec![error(
                    "E_LEX_INVALID_UTF8",
                    "Source is not valid UTF-8",
                    span,
                )],
            );
        }
    };
    let mut lexer = Lexer {
        src,
        file: &file,
        at: Mark {
            byte: 0,
            line: 1,
            col: 1,
        },
        diagnostics: Vec::new(),
    };
    let mut tokens = Vec::new();
    while let Some(c) = lexer.peek() {
        let start = lexer.at;
        lexer.bump();
        if c.is_ascii_whitespace() {
            continue;
        }
        let kind = match lexer.token(start, c) {
            Some(kind) => kind,
            None if c == '/' && src[start.byte..].starts_with("/*") => continue,
            None => TokenKind::Invalid,
        };
        tokens.push(Token {
            kind,
            span: start.span(lexer.at, &file),
        });
    }
    tokens.push(Token {
        kind: TokenKind::Eof,
        span: lexer.at.span(lexer.at, &file),
    });
    lexer.diagnostics.sort_by_key(|diag| diag.span.start);
    (tokens, lexer.diagnostics)
}

#[derive(Clone, Copy)]
struct Mark {
    byte: usize,
    line: usize,
    col: usize,
}

impl Mark {
    fn span(self, end: Self, file: &Arc<str>) -> Span {
        Span {
            file: Arc::clone(file),
            start: self.byte,
            end: end.byte,
            line: self.line,
            col: self.col,
            end_line: end.line,
            end_col: end.col,
        }
    }
}

struct Lexer<'a> {
    src: &'a str,
    file: &'a Arc<str>,
    at: Mark,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> Lexer<'a> {
    fn rest(&self) -> &'a str {
        &self.src[self.at.byte..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.at.byte += c.len_utf8();
        if c == '\n' {
            self.at.line += 1;
            self.at.col = 1;
        } else {
            self.at.col += 1;
        }
        Some(c)
    }

    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn take(&mut self, matches: impl Fn(char) -> bool) -> &'a str {
        let start = self.at.byte;
        while self.peek().is_some_and(&matches) {
            self.bump();
        }
        &self.src[start..self.at.byte]
    }

    fn report(&mut self, code: &'static str, message: &'static str, start: Mark) {
        self.diagnostics
            .push(error(code, message, start.span(self.at, self.file)));
    }

    fn token(&mut self, start: Mark, c: char) -> Option<TokenKind> {
        use TokenKind::*;
        let kind = match c {
            'a'..='z' | 'A'..='Z' | '_' => {
                self.take(word_char);
                word(&self.src[start.byte..self.at.byte])
            }
            '0'..='9' => return self.number(start),
            '"' => return self.string(start).map(String),
            '#' => {
                let hash = self.take(word_char);
                if !(8..=64).contains(&hash.len())
                    || !hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                {
                    self.report(
                        "E_LEX_BAD_HASH",
                        "Expected 8–64 lowercase hex digits after '#'",
                        start,
                    );
                    return std::option::Option::None;
                }
                Hash(hash.into())
            }
            '/' if self.eat('/') => {
                let doc = self.eat('/');
                let rest = self.rest();
                let body = rest.find('\n').map_or(rest, |end| {
                    let line = &rest[..end];
                    line.strip_suffix('\r').unwrap_or(line)
                });
                // ABI 1 carries canonical source as a C string. Comments are emitted verbatim.
                for (i, part) in body.split('\0').enumerate() {
                    if i != 0 {
                        let at = self.at;
                        self.bump();
                        self.report("E_LEX_UNEXPECTED_CHAR", "A comment cannot contain U+0000", at);
                    }
                    self.at.byte += part.len();
                    self.at.col += part.chars().count();
                }
                Comment(if doc {
                    crate::ast::Comment::Doc(body.into())
                } else {
                    crate::ast::Comment::Line(body.into())
                })
            }
            '/' if self.eat('*') => {
                self.block_comment(start);
                return std::option::Option::None;
            }
            '(' => LParen,
            ')' => RParen,
            '[' => LBracket,
            ']' => RBracket,
            '{' => LBrace,
            '}' => RBrace,
            ',' => Comma,
            ':' if self.eat(':') => ColonColon,
            ':' => Colon,
            ';' => Semicolon,
            '.' if self.eat('.') => DotDot,
            '.' => Dot,
            '+' if self.eat('=') => PlusEq,
            '+' => Plus,
            '-' if self.eat('>') => Arrow,
            '-' if self.eat('=') => MinusEq,
            '-' => Minus,
            '*' if self.eat('=') => StarEq,
            '*' => Star,
            '/' if self.eat('=') => SlashEq,
            '/' => Slash,
            '%' if self.eat('=') => PercentEq,
            '%' => Percent,
            '&' if self.eat('&') => AndAnd,
            '&' if self.eat('=') => AmpEq,
            '&' => Amp,
            '|' if self.eat('|') => OrOr,
            '|' if self.eat('=') => PipeEq,
            '|' => Pipe,
            '^' if self.eat('=') => CaretEq,
            '^' => Caret,
            '!' if self.eat('=') => NotEq,
            '!' => Bang,
            '~' => Tilde,
            '<' if self.eat('<') => {
                if self.eat('=') {
                    ShlEq
                } else {
                    Shl
                }
            }
            '<' if self.eat('=') => Le,
            '<' => Lt,
            '>' if self.eat('>') => {
                if self.eat('=') {
                    ShrEq
                } else {
                    Shr
                }
            }
            '>' if self.eat('=') => Ge,
            '>' => Gt,
            '=' if self.eat('=') => EqEq,
            '=' if self.eat('>') => FatArrow,
            '=' => Eq,
            _ => {
                let mut diag = error(
                    "E_LEX_UNEXPECTED_CHAR",
                    "Unexpected character in source",
                    start.span(self.at, self.file),
                );
                diag.details = json!({"found": c});
                self.diagnostics.push(diag);
                return std::option::Option::None;
            }
        };
        std::option::Option::Some(kind)
    }

    fn block_comment(&mut self, start: Mark) {
        let rest = self.rest();
        let close = rest.find("*/");
        let body = &rest[..close.unwrap_or(rest.len())];
        let len = close.map_or(rest.len(), |end| end + 2);
        let end = self.at.byte + len;
        while self.at.byte < end {
            self.bump();
        }
        let span = start.span(self.at, self.file);
        let mut diag = error(
            "E_LEX_BLOCK_COMMENT",
            "Block comments are not supported",
            span.clone(),
        );
        let mut replacement = String::new();
        for (i, line) in body.split('\n').enumerate() {
            if i != 0 {
                replacement.push('\n');
            }
            replacement.push_str("// ");
            replacement.push_str(line);
        }
        let following = self.rest();
        if !following.is_empty() && !following.starts_with('\n') && !following.starts_with("\r\n") {
            replacement.push('\n');
        }
        diag.fixes.push(Fix {
            span,
            replacement,
            description: "Convert to line comments".into(),
        });
        self.diagnostics.push(diag);
    }

    fn number(&mut self, start: Mark) -> Option<TokenKind> {
        let (radix, base) = if self.src.as_bytes()[start.byte] == b'0' && self.eat('x') {
            (Radix::Hex, 16)
        } else if self.src.as_bytes()[start.byte] == b'0' && self.eat('b') {
            (Radix::Binary, 2)
        } else {
            (Radix::Decimal, 10)
        };
        let digits_start = if base == 10 { start.byte } else { self.at.byte };
        self.take(|c| c.is_digit(base) || c == '_');
        let digits = &self.src[digits_start..self.at.byte];
        let mut valid = digit_run(digits);
        let mut float = false;
        if base == 10 {
            if self.rest().as_bytes().starts_with(b".")
                && self
                    .rest()
                    .as_bytes()
                    .get(1)
                    .is_some_and(u8::is_ascii_digit)
            {
                self.bump();
                valid &= digit_run(self.take(|c| c.is_ascii_digit() || c == '_'));
                float = true;
            }
            if self.eat('e') || self.eat('E') {
                if !self.eat('+') {
                    self.eat('-');
                }
                valid &= digit_run(self.take(|c| c.is_ascii_digit() || c == '_'));
                float = true;
            }
        }
        let number = &self.src[start.byte..self.at.byte];
        let suffix = self.take(word_char);
        let ty = primitive(suffix);
        valid &= suffix.is_empty()
            || match ty {
                Some(Primitive::F32 | Primitive::F64) => float,
                Some(Primitive::Bool) | None => false,
                Some(_) => !float,
            };
        if !valid {
            self.report("E_LEX_BAD_NUMBER", "Malformed numeric literal", start);
            return None;
        }
        let normalize = |s: &str| {
            s.bytes()
                .filter(|&b| b != b'_')
                .map(|b| b.to_ascii_lowercase() as char)
                .collect::<String>()
        };
        if float {
            Some(TokenKind::Float(FloatLiteral {
                decimal: normalize_float(normalize(number), ty),
                suffix: ty,
            }))
        } else {
            let digits = digits.trim_start_matches(['0', '_']);
            Some(TokenKind::Integer(IntegerLiteral {
                digits: if digits.is_empty() {
                    "0".into()
                } else {
                    normalize(digits)
                },
                radix,
                suffix: ty,
            }))
        }
    }

    fn string(&mut self, start: Mark) -> Option<String> {
        let mut bytes = Vec::new();
        let mut byte_escapes = Vec::new();
        let errors = self.diagnostics.len();
        loop {
            let at = self.at;
            let c = match self.peek() {
                Some('\n' | '\r') | None => {
                    self.report(
                        "E_LEX_UNTERMINATED_STRING",
                        "Unterminated string literal",
                        start,
                    );
                    return None;
                }
                Some(c) => c,
            };
            self.bump();
            match c {
                '"' => break,
                '\\' => match self.escape() {
                    Some(Escape::Scalar(c)) => {
                        bytes.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes())
                    }
                    Some(Escape::Byte(b)) => {
                        if !b.is_ascii() {
                            byte_escapes.push((bytes.len(), at, self.at));
                        }
                        bytes.push(b);
                    }
                    None => self.report("E_LEX_BAD_ESCAPE", "Invalid string escape", at),
                },
                _ => bytes.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
            }
        }
        if self.diagnostics.len() != errors {
            return None;
        }
        match String::from_utf8(bytes) {
            Ok(text) => Some(text),
            Err(err) => {
                let invalid = err.utf8_error().valid_up_to();
                if let Some((_, from, to)) =
                    byte_escapes.into_iter().find(|&(i, _, _)| i == invalid)
                {
                    self.diagnostics.push(error(
                        "E_LEX_BAD_ESCAPE",
                        "Byte escapes must produce valid UTF-8",
                        from.span(to, self.file),
                    ));
                }
                None
            }
        }
    }

    fn escape(&mut self) -> Option<Escape> {
        let c = match self.peek()? {
            '\n' | '\r' => return None,
            c => c,
        };
        self.bump();
        Some(Escape::Scalar(match c {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            '\\' => '\\',
            '"' => '"',
            '0' => '\0',
            'x' => {
                let mut byte = 0;
                for _ in 0..2 {
                    let digit = self.peek()?.to_digit(16)? as u8;
                    self.bump();
                    byte = byte * 16 + digit;
                }
                return Some(Escape::Byte(byte));
            }
            'u' if self.eat('{') => {
                let hex = self.take(|c| c.is_ascii_hexdigit());
                if !self.eat('}') {
                    return None;
                }
                char::from_u32(u32::from_str_radix(hex, 16).ok()?)?
            }
            _ => return None,
        }))
    }
}

enum Escape {
    Scalar(char),
    Byte(u8),
}

fn digit_run(s: &str) -> bool {
    !s.is_empty() && !s.starts_with('_') && !s.ends_with('_') && !s.contains("__")
}

fn normalize_float(decimal: String, suffix: Option<Primitive>) -> String {
    let nonzero = decimal
        .split('e')
        .next()
        .is_some_and(|s| s.bytes().any(|b| matches!(b, b'1'..=b'9')));
    let narrow = if suffix == Some(Primitive::F64) {
        None
    } else if let Ok(value) = decimal.parse::<f32>()
        && (suffix.is_none() || (value.is_finite() && (value != 0.0 || !nonzero)))
    {
        Some(value)
    } else {
        return decimal;
    };
    let (scientific, wide) = if suffix == Some(Primitive::F32) {
        (format!("{:e}", narrow.unwrap()), None)
    } else if let Ok(value) = decimal.parse::<f64>()
        && value.is_finite()
        && (value != 0.0 || !nonzero)
    {
        (format!("{value:e}"), Some(value))
    } else {
        return decimal;
    };
    let (mantissa, exponent) = scientific.split_once('e').unwrap();
    let digits = mantissa.replace('.', "");
    let scale = exponent.parse::<i32>().unwrap() - (digits.len() as i32 - 1);
    if let (Some(narrow), Some(wide)) = (narrow, wide)
        && scientific.parse::<f32>() != Ok(narrow)
    {
        // Binary64 can land exactly on a binary32 midpoint. Try the decimal grid on both sides.
        let coefficient = digits.parse::<u64>().unwrap();
        return [(coefficient, scale), (coefficient * 10, scale - 1)]
            .into_iter()
            .flat_map(|(n, scale)| [(n - 1, scale), (n + 1, scale)])
            .map(|(n, scale)| float_notation(&n.to_string(), scale))
            .filter(|s| s.parse::<f64>() == Ok(wide) && s.parse::<f32>() == Ok(narrow))
            .min_by_key(String::len)
            .unwrap_or(decimal);
    }
    float_notation(&digits, scale)
}

fn float_notation(digits: &str, scale: i32) -> String {
    let short = if digits == "0" {
        digits
    } else {
        digits.trim_end_matches('0')
    };
    let scale = scale + (digits.len() - short.len()) as i32;
    let digits = short;
    let point = digits.len() as i32 + scale;
    let exponential = format!("{digits}e{scale}");
    let fixed_len = if point <= 0 {
        2 + (-point) as usize + digits.len()
    } else if scale >= 0 {
        point as usize + 2
    } else {
        digits.len() + 1
    };
    if exponential.len() < fixed_len {
        exponential
    } else if point <= 0 {
        format!("0.{:0>width$}{digits}", "", width = (-point) as usize)
    } else if scale >= 0 {
        format!("{digits}{:0>width$}.0", "", width = scale as usize)
    } else {
        let (left, right) = digits.split_at(point as usize);
        format!("{left}.{right}")
    }
}

fn word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn primitive(word: &str) -> Option<Primitive> {
    use Primitive::*;
    Some(match word {
        "bool" => Bool,
        "i8" => I8,
        "i16" => I16,
        "i32" => I32,
        "i64" => I64,
        "u8" => U8,
        "u16" => U16,
        "u32" => U32,
        "u64" => U64,
        "usize" => Usize,
        "f32" => F32,
        "f64" => F64,
        _ => return None,
    })
}

/// Every reserved word with its token: the lexer reads words from this table, and tools list the
/// language's keywords from it (`keywords`).
static KEYWORDS: [(&str, TokenKind); 37] = [
    ("struct", TokenKind::Struct),
    ("enum", TokenKind::Enum),
    ("cell", TokenKind::Cell),
    ("fn", TokenKind::Fn),
    ("extern", TokenKind::Extern),
    ("patch", TokenKind::Patch),
    ("migrate", TokenKind::Migrate),
    ("in", TokenKind::In),
    ("inout", TokenKind::InOut),
    ("move", TokenKind::Move),
    ("let", TokenKind::Let),
    ("mut", TokenKind::Mut),
    ("if", TokenKind::If),
    ("else", TokenKind::Else),
    ("while", TokenKind::While),
    ("for", TokenKind::For),
    ("match", TokenKind::Match),
    ("return", TokenKind::Return),
    ("break", TokenKind::Break),
    ("continue", TokenKind::Continue),
    ("assert", TokenKind::Assert),
    ("true", TokenKind::True),
    ("false", TokenKind::False),
    ("cast", TokenKind::Cast),
    ("truncate", TokenKind::Truncate),
    ("Some", TokenKind::Some),
    ("None", TokenKind::None),
    ("void", TokenKind::Void),
    ("update_point", TokenKind::UpdatePoint),
    ("Arena", TokenKind::Arena),
    ("Seq", TokenKind::Seq),
    ("Bytes", TokenKind::Bytes),
    ("String", TokenKind::StringType),
    ("Handle", TokenKind::Handle),
    ("Option", TokenKind::Option),
    ("str", TokenKind::Str),
    ("_", TokenKind::Underscore),
];

/// The reserved words of the language, in the lexer's order.
pub fn keywords() -> impl Iterator<Item = &'static str> {
    KEYWORDS.iter().map(|(word, _)| *word)
}

fn word(word: &str) -> TokenKind {
    match KEYWORDS.iter().find(|(keyword, _)| *keyword == word) {
        Some((_, token)) => token.clone(),
        None => primitive(word).map_or_else(|| TokenKind::Ident(word.into()), TokenKind::Primitive),
    }
}

fn error(code: &'static str, message: &'static str, span: Span) -> Diagnostic {
    Diagnostic::error(code, span, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<TokenKind> {
        let (tokens, diagnostics) = lex(src, "test.zorn");
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        tokens.into_iter().map(|token| token.kind).collect()
    }

    #[test]
    fn contextual_words_and_operator_boundaries() {
        use TokenKind::*;
        assert_eq!(
            kinds(
                "state caps invariant invariants base remove handles _ _x x++ &mut Option<Handle<Node>> <<= >>= -> => ::"
            ),
            [
                "state",
                "caps",
                "invariant",
                "invariants",
                "base",
                "remove",
                "handles"
            ]
            .map(|s| Ident(s.into()))
            .into_iter()
            .chain([
                Underscore,
                Ident("_x".into()),
                Ident("x".into()),
                Plus,
                Plus,
                Amp,
                Mut,
                Option,
                Lt,
                Handle,
                Lt,
                Ident("Node".into()),
                Shr,
                ShlEq,
                ShrEq,
                Arrow,
                FatArrow,
                ColonColon,
                Eof,
            ])
            .collect::<Vec<_>>(),
        );
    }

    #[test]
    fn normalizes_literals_without_machine_integer_limits() {
        use TokenKind::*;
        let integer = |digits: &str, radix, suffix| {
            Integer(IntegerLiteral {
                digits: digits.into(),
                radix,
                suffix,
            })
        };
        let float = |decimal: &str, suffix| {
            Float(FloatLiteral {
                decimal: decimal.into(),
                suffix,
            })
        };
        let (u8, f32, f64) = (
            crate::ast::Primitive::U8,
            crate::ast::Primitive::F32,
            crate::ast::Primitive::F64,
        );
        assert_eq!(
            kinds(
                "0..10 1. 0x00_DEAD_BEEF_DEAD_BEEF_DEAD_BEEFu8 0b01_01 1_000.0_25e1_0 1E+3 1.234567890f32 1e500f64 1e-500f64"
            ),
            vec![
                integer("0", Radix::Decimal, std::option::Option::None),
                DotDot,
                integer("10", Radix::Decimal, std::option::Option::None),
                integer("1", Radix::Decimal, std::option::Option::None),
                Dot,
                integer(
                    "deadbeefdeadbeefdeadbeef",
                    Radix::Hex,
                    std::option::Option::Some(u8)
                ),
                integer("101", Radix::Binary, std::option::Option::None),
                float("1000025e7", std::option::Option::None),
                float("1e3", std::option::Option::None),
                float("1.2345679", std::option::Option::Some(f32)),
                float("1e500", std::option::Option::Some(f64)),
                float("1e-500", std::option::Option::Some(f64)),
                Eof,
            ],
        );
    }

    #[test]
    fn float_normalization_keeps_both_contextual_roundings() {
        let source = "1.00000005960464477";
        let TokenKind::Float(value) = &kinds(source)[0] else {
            panic!("expected float");
        };
        assert_eq!(value.decimal.parse::<f32>(), source.parse::<f32>());
        assert_eq!(value.decimal.parse::<f64>(), source.parse::<f64>());
        assert!(value.decimal.len() < source.len());
        assert_eq!(kinds(&value.decimal), kinds(source));
    }

    #[test]
    fn canonicalizes_wide_literals_without_changing_their_narrow_rounding() {
        for (source, canonical) in [("1.000e100", "1e100"), ("1.000e-100", "1e-100")] {
            let TokenKind::Float(value) = &kinds(source)[0] else {
                panic!("expected float");
            };
            assert_eq!(value.decimal, canonical);
            assert_eq!(kinds(canonical), kinds(source));
            let suffixed = format!("{source}f32");
            let TokenKind::Float(narrow) = &kinds(&suffixed)[0] else {
                panic!("expected float");
            };
            assert_eq!(narrow.decimal, source); // Preserve the literal for range diagnostics.
        }
    }

    #[test]
    fn comments_and_strings_preserve_unicode_and_byte_spans() {
        let (tokens, diagnostics) = lex(
            "/// hé🙂 \r\n\"é\\xC3\\xA9\\u{1F642}\\n\\t\\r\\\\\\\"\\0\"@",
            "test.zorn",
        );
        assert_eq!(
            tokens[0].kind,
            TokenKind::Comment(Comment::Doc(" hé🙂 ".into()))
        );
        assert_eq!((tokens[0].span.end, tokens[0].span.end_col), (12, 9));
        assert_eq!(tokens[1].kind, TokenKind::String("éé🙂\n\t\r\\\"\0".into()));
        assert_eq!(
            (
                tokens[1].span.start,
                tokens[1].span.line,
                tokens[1].span.col
            ),
            (14, 2, 1)
        );
        let [diag] = diagnostics.as_slice() else {
            panic!("{diagnostics:?}");
        };
        assert_eq!(diag.code, "E_LEX_UNEXPECTED_CHAR");
        assert_eq!((diag.span.start, diag.span.col), (47, 33));
        assert_eq!(
            kinds("//// extra\r")[0],
            TokenKind::Comment(Comment::Doc("/ extra\r".into()))
        );
    }

    #[test]
    fn malformed_literals_point_at_the_token_or_escape() {
        for (src, code, byte, col) in [
            ("  0b102", "E_LEX_BAD_NUMBER", 2, 3),
            ("  0x", "E_LEX_BAD_NUMBER", 2, 3),
            ("  1e-", "E_LEX_BAD_NUMBER", 2, 3),
            ("  2__3", "E_LEX_BAD_NUMBER", 2, 3),
            ("  42f32", "E_LEX_BAD_NUMBER", 2, 3),
            ("  1.0u8", "E_LEX_BAD_NUMBER", 2, 3),
            ("  #AB123456", "E_LEX_BAD_HASH", 2, 3),
            ("  #1234567", "E_LEX_BAD_HASH", 2, 3),
            ("  #12345678g", "E_LEX_BAD_HASH", 2, 3),
            ("  \"oops\n", "E_LEX_UNTERMINATED_STRING", 2, 3),
            (r#""é\q""#, "E_LEX_BAD_ESCAPE", 3, 3),
            (r#""é\x4""#, "E_LEX_BAD_ESCAPE", 3, 3),
            (r#""é\xFF""#, "E_LEX_BAD_ESCAPE", 3, 3),
            (r#""é\u{D800}""#, "E_LEX_BAD_ESCAPE", 3, 3),
        ] {
            let (_, diagnostics) = lex(src, "test.zorn");
            let [diag] = diagnostics.as_slice() else {
                panic!("{src}: {diagnostics:?}");
            };
            assert_eq!(
                (diag.code, diag.span.start, diag.span.col),
                (code, byte, col),
                "{src}"
            );
        }
        for len in [8, 64] {
            let hash = "a".repeat(len);
            assert_eq!(kinds(&format!("#{hash}"))[0], TokenKind::Hash(hash));
        }
        assert_eq!(
            lex(format!("#{}", "a".repeat(65)), "test.zorn").1[0].code,
            "E_LEX_BAD_HASH"
        );
    }

    #[test]
    fn invalid_source_utf8_reports_original_location() {
        let (_, diagnostics) = lex(b"// ok\r\n\"\xc3\xa9\xf0\x9f", "test.zorn");
        let [diag] = diagnostics.as_slice() else {
            panic!("{diagnostics:?}");
        };
        assert_eq!(diag.code, "E_LEX_INVALID_UTF8");
        assert_eq!(
            (
                diag.span.start,
                diag.span.end,
                diag.span.line,
                diag.span.col
            ),
            (10, 12, 2, 3)
        );
    }

    #[test]
    fn block_comment_fix_does_not_comment_out_following_code() {
        let src = "/* first\nsecond */\rfn";
        let (_, diagnostics) = lex(src, "test.zorn");
        let [diag] = diagnostics.as_slice() else {
            panic!("{diagnostics:?}");
        };
        assert_eq!(diag.code, "E_LEX_BLOCK_COMMENT");
        let [fix] = diag.fixes.as_slice() else {
            panic!("{:?}", diag.fixes);
        };
        assert_eq!(fix.span.start, 0);
        let repaired = format!("{}{}", fix.replacement, &src[fix.span.end..]);
        assert_eq!(
            kinds(&repaired),
            vec![
                TokenKind::Comment(Comment::Line("  first".into())),
                TokenKind::Comment(Comment::Line(" second ".into())),
                TokenKind::Fn,
                TokenKind::Eof,
            ],
        );
    }
}
