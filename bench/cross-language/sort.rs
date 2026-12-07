use std::io::{BufRead, BufReader};
use std::time::Instant;
use std::{env, fs::File};

trait Key: Ord + Clone + Default {
    const PASSES: usize;
    fn parse(s: &str) -> Self;
    fn digit(&self, pass: usize) -> usize;
    fn hash(&self) -> u32;
    fn missing() -> Self;
    fn to_buffer(a: &mut [Self], b: &mut [Self], src: usize, dst: usize);
}
impl Key for i64 {
    const PASSES: usize = 4;
    fn parse(s: &str) -> Self { s.parse().unwrap() }
    fn digit(&self, pass: usize) -> usize { (((*self + 2147483648) as u32 >> (pass * 8)) & 255) as usize }
    fn hash(&self) -> u32 {
        assert!((-2147483648..=2147483647).contains(self), "integer outside input range");
        let x = (*self + 2147483648) as u32;
        let mut h = 2166136261u32;
        for i in 0..4 { h = (h ^ ((x >> (i * 8)) & 255)).wrapping_mul(16777619); }
        h
    }
    fn missing() -> Self { 2147483648 }
    fn to_buffer(a: &mut [Self], b: &mut [Self], src: usize, dst: usize) { b[dst] = a[src]; }
}
impl Key for String {
    const PASSES: usize = 10;
    fn parse(s: &str) -> Self { s.to_owned() }
    fn digit(&self, pass: usize) -> usize { self.as_bytes()[9 - pass] as usize }
    fn hash(&self) -> u32 {
        let mut h = 2166136261u32;
        for &c in self.as_bytes() { h = (h ^ u32::from(c)).wrapping_mul(16777619); }
        h
    }
    fn missing() -> Self { "~~~~~~~~~~".into() }
    fn to_buffer(a: &mut [Self], b: &mut [Self], src: usize, dst: usize) { std::mem::swap(&mut a[src], &mut b[dst]); }
}
fn quick<T: Key>(a: &mut [T], lo: usize, hi: usize) {
    if hi - lo < 2 { return; }
    let pivot = a[lo + (hi - lo) / 2].clone();
    let (mut lt, mut i, mut gt) = (lo, lo, hi);
    while i < gt {
        if a[i] < pivot { a.swap(lt, i); lt += 1; i += 1; }
        else if a[i] > pivot { gt -= 1; a.swap(i, gt); }
        else { i += 1; }
    }
    quick(a, lo, lt); quick(a, gt, hi);
}
fn merge_sort<T: Key>(a: &mut Vec<T>, b: &mut Vec<T>) {
    let n = a.len(); let mut width = 1;
    while width < n {
        let mut start = 0;
        while start < n {
            let mid = (start + width).min(n); let end = (mid + width).min(n);
            let (mut left, mut right, mut out) = (start, mid, start);
            while left < mid && right < end {
                if a[left] <= a[right] { T::to_buffer(a, b, left, out); left += 1; }
                else { T::to_buffer(a, b, right, out); right += 1; }
                out += 1;
            }
            while left < mid { T::to_buffer(a, b, left, out); left += 1; out += 1; }
            while right < end { T::to_buffer(a, b, right, out); right += 1; out += 1; }
            start = end;
        }
        std::mem::swap(a, b); width *= 2;
    }
}
fn sift<T: Key>(a: &mut [T], mut root: usize, end: usize) {
    while root * 2 + 1 < end {
        let mut child = root * 2 + 1;
        if child + 1 < end && a[child] < a[child + 1] { child += 1; }
        if a[root] >= a[child] { return; }
        a.swap(root, child); root = child;
    }
}
fn heap_sort<T: Key>(a: &mut [T]) {
    let mut start = a.len() / 2;
    while start > 0 { start -= 1; sift(a, start, a.len()); }
    let mut end = a.len();
    while end > 1 { end -= 1; a.swap(0, end); sift(a, 0, end); }
}
fn radix_sort<T: Key>(a: &mut Vec<T>, b: &mut Vec<T>) {
    for pass in 0..T::PASSES {
        let mut count = [0usize; 256];
        for v in a.iter() { count[v.digit(pass)] += 1; }
        let mut pos = 0;
        for c in &mut count { let len = *c; *c = pos; pos += len; }
        for i in 0..a.len() { let d = a[i].digit(pass); T::to_buffer(a, b, i, count[d]); count[d] += 1; }
        std::mem::swap(a, b);
    }
}
fn searches<T: Key>(a: &[T], answers: &mut [usize]) {
    let missing = T::missing();
    for q in 0..a.len() {
        let key = if q % 2 == 0 { &a[(q * 7919) % a.len()] } else { &missing };
        let (mut lo, mut hi) = (0, a.len());
        while lo < hi { let mid = lo + (hi - lo) / 2; if a[mid] < *key { lo = mid + 1; } else { hi = mid; } }
        answers[q] = lo;
    }
}
fn verify<T: Key>(a: &[T], answers: Option<&[usize]>, expected: u64) {
    let (mut x, mut sum) = (0u32, 0u32);
    for (i, v) in a.iter().enumerate() {
        assert!(i == 0 || a[i - 1] <= *v, "not sorted");
        let h = v.hash(); x ^= h; sum = sum.wrapping_add(h);
        if let Some(answers) = answers {
            let answer = answers[i];
            if i % 2 != 0 { assert_eq!(answer, a.len(), "missing key found"); }
            else {
                let key = &a[(i * 7919) % a.len()];
                assert!(answer < a.len() && &a[answer] == key && (answer == 0 || &a[answer - 1] < key), "invalid lower bound");
            }
        }
    }
    assert_eq!((u64::from(x) << 32) | u64::from(sum), expected, "permutation mismatch");
}
fn run<T: Key>(args: &[String], warmup: usize, samples: usize, expected: u64) {
    let source: Vec<T> = BufReader::new(File::open(&args[3]).unwrap()).lines().map(|l| T::parse(&l.unwrap())).collect();
    assert!(!source.is_empty(), "empty input");
    let mut times = Vec::new();
    for iteration in 0..warmup + samples {
        let mut a = source.clone(); let mut b = vec![T::default(); a.len()];
        let mut answers = if args[2] == "binary_search" { vec![0; a.len()] } else { Vec::new() };
        let start = Instant::now();
        match args[2].as_str() {
            "quicksort" => { let n = a.len(); quick(&mut a, 0, n); }
            "mergesort" => merge_sort(&mut a, &mut b),
            "heapsort" => heap_sort(&mut a),
            "radix" => radix_sort(&mut a, &mut b),
            "binary_search" => searches(&a, &mut answers),
            _ => panic!("unknown algorithm"),
        }
        let elapsed = start.elapsed().as_nanos();
        verify(&a, if answers.is_empty() { None } else { Some(&answers) }, expected);
        if iteration >= warmup { times.push(elapsed); }
    }
    let timings = times.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(",");
    println!("{{\"checksum\":\"{}\",\"ns_per_step\":[{}]}}", expected, timings);
}
fn main() {
    let args: Vec<String> = env::args().collect();
    assert_eq!(args.len(), 7, "kind algorithm input warmup samples checksum required");
    let warmup = args[4].parse().unwrap(); let samples = args[5].parse().unwrap();
    let expected = args[6].parse().unwrap();
    assert!(samples > 0, "invalid samples");
    match args[1].as_str() { "i64" => run::<i64>(&args, warmup, samples, expected),
        "string" => run::<String>(&args, warmup, samples, expected), _ => panic!("invalid kind") }
}
