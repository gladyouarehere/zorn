// Recursive-descent port of AWFY Json (MIT, see AWFY-LICENSE.md).
use std::{env, fs, hint::black_box, time::Instant};

#[allow(dead_code)]
enum Value {
    Null,
    Boolean(bool),
    Number(String),
    Text(String),
    Array(Vec<Value>),
    Object(Vec<(String, Value)>),
}

struct Parser<'a> { input: &'a str, pos: usize }

impl<'a> Parser<'a> {
    fn peek(&self) -> u8 { self.input.as_bytes().get(self.pos).copied().unwrap_or(0) }
    fn take(&mut self) -> u8 {
        let c = self.peek();
        assert_ne!(c, 0, "unexpected end of input");
        self.pos += 1;
        c
    }
    fn expect(&mut self, c: u8) { assert_eq!(self.take(), c); }
    fn whitespace(&mut self) {
        while matches!(self.peek(), b' ' | b'\t' | b'\r' | b'\n') { self.pos += 1; }
    }
    fn text(&mut self) -> String {
        self.expect(b'"');
        let mut start = self.pos;
        let mut result = String::new();
        loop {
            match self.peek() {
                0..=31 => panic!("invalid string"),
                b'"' => {
                    result.push_str(&self.input[start..self.pos]);
                    self.pos += 1;
                    return result;
                }
                b'\\' => {
                    result.push_str(&self.input[start..self.pos]);
                    self.pos += 1;
                    let ch = match self.take() {
                        b'"' => '"', b'/' => '/', b'\\' => '\\', b'b' => '\x08',
                        b'f' => '\x0c', b'n' => '\n', b'r' => '\r', b't' => '\t',
                        _ => panic!("invalid escape"),
                    };
                    result.push(ch);
                    start = self.pos;
                }
                _ => self.pos += 1,
            }
        }
    }
    fn number(&mut self) -> String {
        let start = self.pos;
        if self.peek() == b'-' { self.pos += 1; }
        let first = self.take();
        assert!(first.is_ascii_digit());
        if first != b'0' { while self.peek().is_ascii_digit() { self.pos += 1; } }
        if self.peek() == b'.' {
            self.pos += 1;
            assert!(self.peek().is_ascii_digit());
            while self.peek().is_ascii_digit() { self.pos += 1; }
        }
        if matches!(self.peek(), b'e' | b'E') {
            self.pos += 1;
            if matches!(self.peek(), b'+' | b'-') { self.pos += 1; }
            assert!(self.peek().is_ascii_digit());
            while self.peek().is_ascii_digit() { self.pos += 1; }
        }
        self.input[start..self.pos].to_owned()
    }
    fn value(&mut self) -> Value {
        self.whitespace();
        match self.peek() {
            b'"' => Value::Text(self.text()),
            b'[' => {
                self.pos += 1;
                self.whitespace();
                let mut values = Vec::new();
                if self.peek() != b']' {
                    loop {
                        values.push(self.value());
                        self.whitespace();
                        if self.peek() != b',' { break; }
                        self.pos += 1;
                    }
                }
                self.expect(b']');
                Value::Array(values)
            }
            b'{' => {
                self.pos += 1;
                self.whitespace();
                let mut members = Vec::new();
                if self.peek() != b'}' {
                    loop {
                        self.whitespace();
                        let name = self.text();
                        self.whitespace();
                        self.expect(b':');
                        let value = self.value();
                        members.push((name, value));
                        self.whitespace();
                        if self.peek() != b',' { break; }
                        self.pos += 1;
                    }
                }
                self.expect(b'}');
                Value::Object(members)
            }
            b'n' => { for c in b"null" { self.expect(*c); } Value::Null }
            b't' => { for c in b"true" { self.expect(*c); } Value::Boolean(true) }
            b'f' => { for c in b"false" { self.expect(*c); } Value::Boolean(false) }
            _ => Value::Number(self.number()),
        }
    }
    fn parse(&mut self) -> Value {
        let result = self.value();
        self.whitespace();
        assert_eq!(self.pos, self.input.len());
        result
    }
}

fn member<'a>(value: &'a Value, key: &str) -> &'a Value {
    if let Value::Object(members) = value {
        &members.iter().rev().find(|(name, _)| name == key).expect("missing member").1
    } else { panic!("expected object") }
}
fn kernel(input: &str) -> usize {
    let root = Parser { input, pos: 0 }.parse();
    let head = member(&root, "head");
    assert!(matches!(member(head, "requestCounter"), Value::Number(n) if n == "4"));
    let ops = member(&root, "operations");
    if let Value::Array(items) = ops {
        assert_eq!(items.len(), 156);
        assert!(matches!(&items[0], Value::Array(first) if first.len() == 2
            && matches!(&first[0], Value::Text(s) if s == "destroy")
            && matches!(&first[1], Value::Text(s) if s == "w54")));
    } else { panic!("expected operations array") }
    black_box(&root);
    156
}

fn main() {
    let args: Vec<_> = env::args().collect();
    assert_eq!(args.len(), 4);
    let input = fs::read_to_string(&args[1]).expect("fixture");
    let warmup: usize = args[2].parse().expect("warmup");
    let samples: usize = args[3].parse().expect("samples");
    assert!(samples > 0);
    let first = kernel(&input);
    for _ in 0..warmup { kernel(&input); }
    let mut times = Vec::with_capacity(samples);
    let mut last = 0;
    for _ in 0..samples {
        let start = Instant::now();
        last = kernel(&input);
        times.push(start.elapsed().as_nanos());
    }
    println!("{{\"result\":{first},\"result_final\":{last},\"ns_per_step\":{times:?}}}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_nested_values_names_escapes_and_number_spelling() {
        let input = r#" {"array":[null,true,false,-12.5e+2,"A\n\"B","λ",{},[]],"dup":1,"dup":2} "#;
        let root = Parser { input, pos: 0 }.parse();
        let Value::Array(values) = member(&root, "array") else { panic!("array") };
        assert_eq!(values.len(), 8);
        assert!(matches!(&values[0], Value::Null));
        assert!(matches!(&values[1], Value::Boolean(true)));
        assert!(matches!(&values[2], Value::Boolean(false)));
        assert!(matches!(&values[3], Value::Number(s) if s == "-12.5e+2"));
        assert!(matches!(&values[4], Value::Text(s) if s == "A\n\"B"));
        assert!(matches!(&values[5], Value::Text(s) if s == "λ"));
        assert!(matches!(&values[6], Value::Object(v) if v.is_empty()));
        assert!(matches!(&values[7], Value::Array(v) if v.is_empty()));
        assert!(matches!(member(&root, "dup"), Value::Number(s) if s == "2"));
    }

    #[test]
    fn rejects_trailing_commas_and_bad_numbers() {
        for input in ["[1,]", "{\"a\":1,}", "01", "1e+", "\"bad\\q\""] {
            assert!(std::panic::catch_unwind(|| Parser { input, pos: 0 }.parse()).is_err(), "{input}");
        }
    }
}
