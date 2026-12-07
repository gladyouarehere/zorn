use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{env, fs, hint::black_box, time::Instant};

struct Counting;
static ALLOCS: AtomicU64 = AtomicU64::new(0);
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) { unsafe { System.dealloc(ptr, layout) } }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, size) }
    }
}
#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn csv(b: &[u8]) -> Option<u64> {
    let (mut i, mut state, mut fields, mut sum) = (0usize, 0u8, 1u64, 0u64);
    while i < b.len() {
        let c = b[i];
        if state == 2 {
            if c == b'"' {
                if i + 1 < b.len() && b[i + 1] == b'"' { sum += 34; i += 1; }
                else { state = 3; }
            } else {
                if (c < 32 && c != b'\r' && c != b'\n') || c == 127 { return None; }
                sum += c as u64;
            }
        } else if c == b',' { fields += 1; state = 0; }
        else if c == b'\r' && i + 1 < b.len() && b[i + 1] == b'\n' {
            if fields != 4 { return None; }
            sum += fields * 13 + 257;
            fields = 1; state = 0; i += 1;
        } else if c == b'\r' || c == b'\n' || state == 3 { return None; }
        else if c == b'"' { if state != 0 { return None; } state = 2; }
        else { if c < 32 || c == 127 { return None; } state = 1; sum += c as u64; }
        i += 1;
    }
    if state == 2 { return None; }
    if state != 0 || fields != 1 {
        if fields != 4 { return None; }
        sum += fields * 13 + 257;
    }
    Some(sum)
}

fn log(text: &str) -> Option<u64> {
    let mut sum = 0u64;
    for line in text.split_inclusive('\n') {
        let record = line.strip_suffix('\n')?;
        let (ip, rest) = record.split_once(" - ")?;
        let mut count = 0;
        for part in ip.split('.') {
            count += 1;
            if part.is_empty() || part.len() > 3 || !part.bytes().all(|c| c.is_ascii_digit()) ||
               part.parse::<u32>().ok()? > 255 { return None; }
        }
        if count != 4 { return None; }
        let (user, rest) = rest.split_once(" [")?;
        if user.is_empty() || user.bytes().any(|c| c == b' ' || c == b'\r' || c == b'\n') { return None; }
        let (date, rest) = rest.split_once("] \"")?;
        if date.is_empty() || date.bytes().any(|c| matches!(c, b'[' | b']' | b'\r' | b'\n')) { return None; }
        let (method, rest) = rest.split_once(' ')?;
        if method.is_empty() || !method.bytes().all(|c| c.is_ascii_uppercase()) { return None; }
        let (path, rest) = rest.split_once(' ')?;
        if path.is_empty() || path.bytes().any(|c| c == b'\r' || c == b'\n') { return None; }
        let rest = rest.strip_prefix("HTTP/1.1\" ")?;
        let (status, count) = rest.split_once(' ')?;
        if status.len() != 3 || !status.bytes().all(|c| c.is_ascii_digit()) ||
           count.is_empty() || !count.bytes().all(|c| c.is_ascii_digit()) { return None; }
        let status: u64 = status.parse().ok()?;
        let count: u32 = count.parse().ok()?;
        if !(100..=599).contains(&status) { return None; }
        sum += line.bytes().map(u64::from).sum::<u64>() + 257 + status * 13 + u64::from(count);
    }
    Some(sum)
}

fn kernel(input: &[u8], op: usize) -> (bool, u64) {
    let text = match std::str::from_utf8(input) { Ok(s) => black_box(s.to_owned()), Err(_) => return (false, 0) };
    let result = match op {
        0 => Some(text.len() as u64),
        1 => {
            let (mut pos, mut sum) = (0, 0u64);
            while let Some(at) = text[pos..].find("needle") {
                let found = pos + at;
                sum += found as u64 + 257;
                pos = found + 6;
            }
            Some(sum)
        }
        2 => {
            let (mut pos, mut sum) = (0, 0u64);
            while pos < text.len() {
                let mut end = (pos + 4096).min(text.len());
                while !text.is_char_boundary(end) { end += 1; }
                let part = black_box(text[pos..end].to_owned());
                sum += part.len() as u64 + u64::from(part.as_bytes()[0]);
                pos = end;
            }
            Some(sum)
        }
        3 => Some(text.chars().map(|c| c as u64).sum()),
        4 => csv(text.as_bytes()),
        5 => log(&text),
        _ => panic!("bad operation"),
    };
    result.map_or((false, 0), |sum| (true, sum))
}

fn main() {
    let args: Vec<_> = env::args().collect();
    assert_eq!(args.len(), 5);
    let data = fs::read(&args[1]).unwrap();
    let op: usize = args[2].parse().unwrap();
    let warmup: usize = args[3].parse().unwrap();
    let samples: usize = args[4].parse().unwrap();
    assert!(op <= 5 && samples > 0);
    let mut times = Vec::with_capacity(samples);
    let mut allocations = Vec::with_capacity(samples);
    let mut expected = None;
    for i in 0..warmup + samples {
        let before = ALLOCS.load(Ordering::Relaxed);
        let start = Instant::now();
        let result = black_box(kernel(black_box(&data), op));
        let ns = start.elapsed().as_nanos();
        let calls = ALLOCS.load(Ordering::Relaxed) - before;
        if let Some(old) = expected { assert_eq!(old, result); } else { expected = Some(result); }
        if i >= warmup { times.push(ns); allocations.push(calls); }
    }
    let (accepted, checksum) = expected.unwrap();
    println!("{{\"accepted\":{accepted},\"checksum\":{checksum},\"ns_per_step\":{times:?},\"allocation_calls\":{allocations:?}}}");
}
