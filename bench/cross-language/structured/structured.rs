use std::alloc::{GlobalAlloc, Layout, System};
use std::env;
use std::fs;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;

struct Counted;
static ACTIVE: AtomicBool = AtomicBool::new(false);
static COUNT: AtomicUsize = AtomicUsize::new(0);
unsafe impl GlobalAlloc for Counted {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if ACTIVE.load(Ordering::Relaxed) { COUNT.fetch_add(1, Ordering::Relaxed); }
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if ACTIVE.load(Ordering::Relaxed) { COUNT.fetch_add(1, Ordering::Relaxed); }
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        if ACTIVE.load(Ordering::Relaxed) { COUNT.fetch_add(1, Ordering::Relaxed); }
        unsafe { System.realloc(p, layout, size) }
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) { unsafe { System.dealloc(p, layout) } }
}
#[global_allocator]
static ALLOC: Counted = Counted;

enum Node { Text(String), Array(Vec<Node>) }
struct Parser<'a> { data: &'a [u8], pos: usize, fmt: u32 }
impl Parser<'_> {
    fn starts(&self, token: &[u8]) -> bool { self.data[self.pos..].starts_with(token) }
    fn eat(&mut self, token: &[u8]) { assert!(self.starts(token), "unexpected token"); self.pos += token.len(); }
    fn ws(&mut self) {
        while self.pos < self.data.len() && b" \t\r\n".contains(&self.data[self.pos]) { self.pos += 1; }
    }
    fn text(&mut self) -> Node {
        let xml = self.fmt == 2;
        self.eat(if xml { b"<string>" } else { b"\"" });
        let mut out = String::new();
        loop {
            assert!(self.pos < self.data.len(), "unterminated string");
            let mut c = self.data[self.pos]; self.pos += 1;
            if xml && c == b'<' { self.pos -= 1; self.eat(b"</string>"); break; }
            if !xml && c == b'"' { break; }
            if xml && c == b'&' {
                if self.starts(b"amp;") { self.eat(b"amp;"); c = b'&'; }
                else if self.starts(b"lt;") { self.eat(b"lt;"); c = b'<'; }
                else if self.starts(b"gt;") { self.eat(b"gt;"); c = b'>'; }
                else if self.starts(b"quot;") { self.eat(b"quot;"); c = b'"'; }
                else if self.starts(b"apos;") { self.eat(b"apos;"); c = b'\''; }
                else { panic!("entity"); }
            } else if !xml && c == b'\\' {
                assert!(self.pos < self.data.len(), "escape");
                c = match self.data[self.pos] { b'n' => b'\n', b't' => b'\t', b'r' => b'\r',
                                               b'"' => b'"', b'\\' => b'\\', _ => panic!("escape") };
                self.pos += 1;
            } else {
                assert!((32..127).contains(&c) || xml && b"\t\r\n".contains(&c), "character");
            }
            out.push(char::from(c));
        }
        Node::Text(out)
    }
    fn value(&mut self) -> Node {
        self.ws(); assert!(self.pos < self.data.len(), "missing value");
        let (open, close): (&[u8], &[u8]) = match self.fmt {
            2 => (b"<array>", b"</array>"), 3 => (b"(", b")"), _ => (b"[", b"]"),
        };
        if !self.starts(open) { return self.text(); }
        self.eat(open);
        let mut result = Vec::new();
        loop {
            let before = self.pos;
            self.ws();
            if self.starts(close) { self.eat(close); return Node::Array(result); }
            assert!(result.is_empty() || self.fmt != 3 || before != self.pos, "missing separator");
            if !result.is_empty() && self.fmt <= 1 { self.eat(b","); }
            result.push(self.value());
        }
    }
    fn parse(&mut self) -> Node {
        self.ws();
        if self.fmt == 0 { self.eat(b"value"); self.ws(); self.eat(b"="); }
        let root = self.value(); self.ws();
        assert_eq!(self.pos, self.data.len(), "trailing input");
        root
    }
}
fn write_value(node: &Node, fmt: u32, out: &mut String) {
    match node {
        Node::Text(text) => {
            out.push_str(if fmt == 2 { "<string>" } else { "\"" });
            for c in text.chars() {
                match (fmt, c) {
                    (2, '&') => out.push_str("&amp;"), (2, '<') => out.push_str("&lt;"), (2, '>') => out.push_str("&gt;"),
                    (_, '"') if fmt != 2 => out.push_str("\\\""), (_, '\\') if fmt != 2 => out.push_str("\\\\"),
                    (_, '\n') if fmt != 2 => out.push_str("\\n"), (_, '\t') if fmt != 2 => out.push_str("\\t"),
                    (_, '\r') if fmt != 2 => out.push_str("\\r"), _ => out.push(c),
                }
            }
            out.push_str(if fmt == 2 { "</string>" } else { "\"" });
        }
        Node::Array(children) => {
            out.push_str(if fmt == 2 { "<array>" } else if fmt == 3 { "(" } else { "[" });
            for (i, child) in children.iter().enumerate() {
                if i > 0 { out.push_str(if fmt == 2 { "" } else if fmt == 3 { " " } else { "," }); }
                write_value(child, fmt, out);
            }
            out.push_str(if fmt == 2 { "</array>" } else if fmt == 3 { ")" } else { "]" });
        }
    }
}
fn serialize(root: &Node, fmt: u32) -> String {
    let mut out = String::new();
    if fmt == 0 { out.push_str("value="); }
    write_value(root, fmt, &mut out); out.push('\n'); out
}
fn measure<T>(f: impl FnOnce() -> T) -> (T, u128, usize) {
    COUNT.store(0, Ordering::Relaxed); ACTIVE.store(true, Ordering::Relaxed);
    let start = Instant::now(); let value = f(); let elapsed = start.elapsed().as_nanos();
    ACTIVE.store(false, Ordering::Relaxed); (value, elapsed, COUNT.load(Ordering::Relaxed))
}
fn main() {
    let args: Vec<_> = env::args().collect(); assert_eq!(args.len(), 5);
    let data = fs::read(&args[1]).expect("read");
    let fmt: u32 = args[2].parse().expect("format"); assert!(fmt <= 3);
    let (root, parse_ns, parse_allocations) = measure(|| Parser { data: &data, pos: 0, fmt }.parse());
    let (result, serialize_ns, serialize_allocations) = measure(|| serialize(&root, fmt));
    fs::write(&args[3], result).expect("write");
    fs::write(&args[4], serialize(&root, 3)).expect("write");
    println!("{{\"parse_ns\":{parse_ns},\"serialize_ns\":{serialize_ns},\"parse_allocations\":{parse_allocations},\"serialize_allocations\":{serialize_allocations}}}");
}
