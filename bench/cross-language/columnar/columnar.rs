// Columnar query benchmark: Rust port. See README.md for the contract.
// usage: columnar ROWS MODE WARMUP ITERATIONS   (MODE 0 filter, 1 aggregate, 2 join)
use std::io::{self, Write};
use std::process;
use std::time::Instant;

const GROUPS: u32 = 65536;
const KEY_MULTIPLIER: u32 = 0x2545_F491;
const HASH_MULTIPLIER: u32 = 0x9E37_79B1;
const FNV_BASIS: u32 = 2_166_136_261;
const FNV_PRIME: u32 = 16_777_619;
const USAGE: &str = "usage: columnar ROWS MODE WARMUP ITERATIONS";

struct Table {
    n: u32,
    m: u32,
    cust: Vec<u32>,
    grp: Vec<u32>,
    quantity: Vec<u32>,
    price: Vec<u32>,
    discount: Vec<u32>,
    date: Vec<u32>,
    dkey: Vec<u32>,
    region: Vec<u32>,
}

impl Table {
    fn revenue(&self, i: usize) -> u32 {
        self.price[i] * (100 - self.discount[i])
    }
}

#[derive(Clone, Copy, Default)]
struct Outcome {
    count: u64,
    total: u64,
    digest: u32,
}

fn fail(what: &str) -> ! {
    eprintln!("columnar: {what}");
    process::exit(2);
}

fn next(x: &mut u32) -> u32 {
    *x ^= *x << 13;
    *x ^= *x >> 17;
    *x ^= *x << 5;
    *x
}

fn fold(h: u32, v: u32) -> u32 {
    (h ^ v).wrapping_mul(FNV_PRIME)
}

fn capacity(entries: u32) -> u32 {
    let mut cap = 1;
    while cap < 2 * entries {
        cap *= 2;
    }
    cap
}

fn slot_of(key: u32, bits: u32) -> usize {
    if bits == 0 { 0 } else { (key.wrapping_mul(HASH_MULTIPLIER) >> (32 - bits)) as usize }
}

fn generate(n: u32) -> Table {
    let m = (n / 8).max(1);
    let (rows, dims) = (n as usize, m as usize);
    let mut t = Table {
        n,
        m,
        cust: vec![0; rows],
        grp: vec![0; rows],
        quantity: vec![0; rows],
        price: vec![0; rows],
        discount: vec![0; rows],
        date: vec![0; rows],
        dkey: vec![0; dims],
        region: vec![0; dims],
    };
    let (mut x, domain) = (2_463_534_242u32, m + m / 4);
    for j in 0..dims {
        t.dkey[j] = (j as u32).wrapping_mul(KEY_MULTIPLIER) & 0x7FFF_FFFF;
        t.region[j] = next(&mut x) % 25;
    }
    for i in 0..rows {
        t.cust[i] = (next(&mut x) % domain).wrapping_mul(KEY_MULTIPLIER) & 0x7FFF_FFFF;
        t.grp[i] = (next(&mut x) % GROUPS) * 7919 + 1;
        t.quantity[i] = next(&mut x) % 50 + 1;
        t.price[i] = next(&mut x) % 100_000 + 100;
        t.discount[i] = next(&mut x) % 11;
        t.date[i] = next(&mut x) % 2557;
    }
    t
}

fn filter(t: &Table) -> Outcome {
    let mut sel = Vec::new();
    for i in 0..t.n as usize {
        let (date, discount) = (t.date[i], t.discount[i]);
        if (365..1460).contains(&date) && (2..=8).contains(&discount) && t.quantity[i] < 30 {
            sel.push(i as u32);
        }
    }
    let mut r = Outcome { count: sel.len() as u64, ..Outcome::default() };
    for &i in &sel {
        let rev = t.revenue(i as usize);
        r.total += u64::from(rev);
        r.digest = r.digest.wrapping_add(fold(fold(FNV_BASIS, i), rev));
    }
    r
}

fn aggregate(t: &Table) -> Outcome {
    let cap = capacity(t.n.min(GROUPS));
    let (bits, mask) = (cap.trailing_zeros(), cap as usize - 1);
    let mut slots = vec![0u32; cap as usize];
    let (mut key, mut count, mut qty, mut low, mut high) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut sum: Vec<u64> = Vec::new();
    for i in 0..t.n as usize {
        let k = t.grp[i];
        let mut s = slot_of(k, bits);
        let mut g = slots[s] as usize;
        while g != 0 && key[g - 1] != k {
            s = (s + 1) & mask;
            g = slots[s] as usize;
        }
        let (rev, p) = (t.revenue(i), t.price[i]);
        if g == 0 {
            slots[s] = key.len() as u32 + 1;
            key.push(k);
            count.push(1u32);
            qty.push(t.quantity[i]);
            sum.push(u64::from(rev));
            low.push(p);
            high.push(p);
        } else {
            let g = g - 1;
            count[g] += 1;
            qty[g] += t.quantity[i];
            sum[g] += u64::from(rev);
            low[g] = low[g].min(p);
            high[g] = high[g].max(p);
        }
    }
    let mut r = Outcome { count: key.len() as u64, ..Outcome::default() };
    for g in 0..key.len() {
        let h = fold(fold(fold(FNV_BASIS, key[g]), count[g]), qty[g]);
        let h = fold(fold(h, sum[g] as u32), (sum[g] >> 32) as u32);
        r.digest = r.digest.wrapping_add(fold(fold(h, low[g]), high[g]));
        r.total += sum[g];
    }
    r
}

fn join(t: &Table) -> Outcome {
    let cap = capacity(t.m);
    let (bits, mask) = (cap.trailing_zeros(), cap as usize - 1);
    let mut slots = vec![0u32; cap as usize];
    for j in 0..t.m as usize {
        let mut s = slot_of(t.dkey[j], bits);
        while slots[s] != 0 {
            s = (s + 1) & mask;
        }
        slots[s] = j as u32 + 1;
    }
    let (mut left, mut right) = (Vec::new(), Vec::new());
    for i in 0..t.n as usize {
        let k = t.cust[i];
        let mut s = slot_of(k, bits);
        loop {
            let e = slots[s] as usize;
            if e == 0 {
                break;
            }
            if t.dkey[e - 1] == k {
                left.push(i as u32);
                right.push(e as u32 - 1);
                break;
            }
            s = (s + 1) & mask;
        }
    }
    let mut r = Outcome { count: left.len() as u64, ..Outcome::default() };
    for (&i, &j) in left.iter().zip(&right) {
        let region = t.region[j as usize];
        r.total += u64::from(t.revenue(i as usize)) * u64::from(region + 1);
        r.digest = r.digest.wrapping_add(fold(fold(fold(FNV_BASIS, i), j), region));
    }
    r
}

fn arg(s: &str, max: u32) -> u32 {
    match s.parse::<u32>() {
        Ok(v) if s.bytes().all(|b| b.is_ascii_digit()) && v <= max => v,
        _ => fail(USAGE),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 5 {
        fail(USAGE);
    }
    let (n, mode) = (arg(&args[1], 1 << 24), arg(&args[2], 2) as usize);
    let (warmup, iterations) = (arg(&args[3], 1000), arg(&args[4], 1000) as usize);
    if n == 0 {
        fail("ROWS must be positive");
    }
    let names = ["filter", "aggregate", "join"];
    let run: [fn(&Table) -> Outcome; 3] = [filter, aggregate, join];
    let start = Instant::now();
    let t = generate(n);
    let generate_ns = start.elapsed().as_nanos();
    let mut results = Vec::with_capacity(iterations);
    let mut elapsed = Vec::with_capacity(iterations);
    for _ in 0..warmup {
        let _ = run[mode](&t);
    }
    for _ in 0..iterations {
        let start = Instant::now();
        let r = run[mode](&t);
        elapsed.push(start.elapsed().as_nanos());
        results.push(r);
    }
    fn list<T: ToString>(values: impl Iterator<Item = T>) -> String {
        values.map(|v| v.to_string()).collect::<Vec<_>>().join(",")
    }
    let mut out = io::stdout().lock();
    writeln!(
        out,
        "{{\"rows\":{n},\"mode\":\"{}\",\"generate_ns\":{generate_ns},\"elapsed_ns\":[{}],\"counts\":[{}],\"totals\":[{}],\"digests\":[{}]}}",
        names[mode],
        list(elapsed.iter()),
        list(results.iter().map(|r| r.count)),
        list(results.iter().map(|r| r.total)),
        list(results.iter().map(|r| r.digest))
    )
    .unwrap_or_else(|_| fail("cannot write output"));
}
