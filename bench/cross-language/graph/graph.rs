use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::io::{self, Write};
use std::time::Instant;
fn width(n: usize) -> usize {
    match n {
        16 => 4,
        100 => 10,
        10000 => 100,
        50000 => 200,
        200000 => 400,
        _ => panic!("invalid size"),
    }
}
fn wall(v: usize, w: usize) -> bool {
    v / w != 0 && v % w != w - 1 && (v * 31 + 12345) % 7 == 0
}
fn run(n: usize, mode: usize) -> (u64, Vec<usize>, Vec<usize>) {
    let w = width(n);
    let mut seed = 12345u32;
    let mut g: Vec<Vec<(usize, u32)>> = vec![Vec::new(); n];
    for (i, edges) in g.iter_mut().enumerate() {
        if mode == 4 {
            if !wall(i, w) {
                if i >= w && !wall(i - w, w) {
                    edges.push((i - w, 1));
                }
                if i % w + 1 < w && !wall(i + 1, w) {
                    edges.push((i + 1, 1));
                }
                if i + w < n && !wall(i + w, w) {
                    edges.push((i + w, 1));
                }
                if i % w > 0 && !wall(i - 1, w) {
                    edges.push((i - 1, 1));
                }
            }
        } else {
            if mode != 3 {
                edges.push(((i + 1) % n, ((i * 17 + 12345) % 9 + 1) as u32));
            }
            for _ in 0..3 {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let a = seed as usize;
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                if mode == 3 {
                    if i + 1 < n {
                        edges.push((i + 1 + a % (n - i - 1), 1));
                    }
                } else {
                    edges.push((a % n, seed % 9 + 1));
                }
            }
        }
    }
    let mut order = Vec::new();
    let mut path = Vec::new();
    let checksum;
    if mode == 0 || mode == 4 {
        let mut dist = vec![1073741823u32; n];
        let mut seen = vec![false; n];
        let mut previous = vec![0usize; n];
        let h = |i: usize| (w - 1 - i % w + n / w - 1 - i / w) as u32;
        let mut heap = BinaryHeap::new();
        dist[0] = 0;
        heap.push(Reverse((if mode == 4 { h(0) } else { 0 }, 0usize, 0u32)));
        while let Some(Reverse((_, v, d))) = heap.pop() {
            if seen[v] || d != dist[v] {
                continue;
            }
            seen[v] = true;
            order.push(v);
            if mode == 4 && v == n - 1 {
                break;
            }
            for &(to, weight) in &g[v] {
                let next = d + weight;
                if next < dist[to] {
                    dist[to] = next;
                    if mode == 4 {
                        previous[to] = v;
                    }
                    heap.push(Reverse((
                        next + if mode == 4 { h(to) } else { 0 },
                        to,
                        next,
                    )));
                }
            }
        }
        checksum = if mode == 4 {
            let mut v = n - 1;
            while v != 0 {
                path.push(v);
                v = previous[v];
            }
            path.push(0);
            path.reverse();
            dist[n - 1] as u64
        } else {
            dist.iter()
                .enumerate()
                .map(|(i, &d)| (i as u64 + 1) * d as u64)
                .sum()
        };
    } else {
        let mut queue = Vec::new();
        let mut head = 0;
        let mut seen = vec![false; n];
        let mut degree = vec![0u32; n];
        if mode == 3 {
            for edges in &g {
                for &(to, _) in edges {
                    degree[to] += 1;
                }
            }
            for (i, &d) in degree.iter().enumerate() {
                if d == 0 {
                    queue.push(i);
                }
            }
        } else {
            seen[0] = true;
            queue.push(0);
        }
        while head < queue.len() {
            let v = if mode == 2 {
                queue.pop().unwrap()
            } else {
                let v = queue[head];
                head += 1;
                v
            };
            order.push(v);
            for &(to, _) in &g[v] {
                if mode == 3 {
                    degree[to] -= 1;
                    if degree[to] == 0 {
                        queue.push(to);
                    }
                } else if !seen[to] {
                    seen[to] = true;
                    queue.push(to);
                }
            }
        }
        checksum = order.len() as u64;
    }
    (checksum, order, path)
}
fn main() {
    let mut args = std::env::args().skip(1);
    let n: usize = args.next().unwrap().parse().unwrap();
    let mode: usize = args.next().unwrap().parse().unwrap();
    let now = Instant::now();
    let (checksum, order, path) = run(n, mode);
    let ns = now.elapsed().as_nanos();
    let mut out = io::BufWriter::new(io::stdout().lock());
    write!(
        out,
        "{{\"checksum\":{},\"elapsed_ns\":{},\"order\":[",
        checksum, ns
    )
    .unwrap();
    for (i, v) in order.iter().enumerate() {
        if i > 0 {
            write!(out, ",").unwrap();
        }
        write!(out, "{}", v).unwrap();
    }
    write!(out, "],\"path\":[").unwrap();
    for (i, v) in path.iter().enumerate() {
        if i > 0 {
            write!(out, ",").unwrap();
        }
        write!(out, "{}", v).unwrap();
    }
    writeln!(out, "]}}").unwrap();
}
