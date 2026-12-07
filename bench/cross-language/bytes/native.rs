use std::{env, fs, process, time::Instant};
const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];
fn sha256(data: &[u8]) -> [u32; 8] {
    let mut h = [
        0x6a09e667u32,
        0xbb67ae85,
        0x3c6ef372,
        0xa54ff53a,
        0x510e527f,
        0x9b05688c,
        0x1f83d9ab,
        0x5be0cd19,
    ];
    let n = data.len();
    let total = ((n + 72) / 64) * 64;
    let bits = (n as u64) * 8;
    for block in (0..total).step_by(64) {
        let mut w = [0u32; 64];
        for (i, word) in w.iter_mut().enumerate().take(16) {
            for j in 0..4 {
                let p = block + i * 4 + j;
                let b = if p < n {
                    data[p] as u32
                } else if p == n {
                    128
                } else if p >= total - 8 {
                    ((bits >> ((total - 1 - p) * 8)) & 255) as u32
                } else {
                    0
                };
                *word = (*word << 8) | b;
            }
        }
        for i in 16..64 {
            let x = w[i - 15];
            let y = w[i - 2];
            w[i] = w[i - 16]
                .wrapping_add(x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3))
                .wrapping_add(w[i - 7])
                .wrapping_add(y.rotate_right(17) ^ y.rotate_right(19) ^ (y >> 10));
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut z] = h;
        for i in 0..64 {
            let t1 = z
                .wrapping_add(e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25))
                .wrapping_add((e & f) ^ (!e & g))
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let t2 = (a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22))
                .wrapping_add((a & b) ^ (a & c) ^ (b & c));
            z = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (v, x) in h.iter_mut().zip([a, b, c, d, e, f, g, z]) {
            *v = v.wrapping_add(x);
        }
    }
    h
}
fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (i, v) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = (c >> 1) ^ if c & 1 != 0 { 0xedb88320 } else { 0 };
        }
        *v = c;
    }
    let mut c = 0xffffffffu32;
    for &b in data {
        c = table[((c ^ b as u32) & 255) as usize] ^ (c >> 8);
    }
    c ^ 0xffffffff
}
fn fnv1a(data: &[u8]) -> u32 {
    let mut h = 2166136261u32;
    for &b in data {
        h = (h ^ b as u32).wrapping_mul(16777619);
    }
    h
}
fn ext(out: &mut Vec<u8>, mut n: usize) {
    while n >= 255 {
        out.push(255);
        n -= 255;
    }
    out.push(n as u8);
}
fn compress(data: &[u8], out: &mut Vec<u8>) {
    out.clear();
    let n = data.len();
    let (mut anchor, mut pos) = (0, 0);
    let mut table = [0u32; 4096];
    while pos + 12 <= n {
        let word = (data[pos] as u32)
            | ((data[pos + 1] as u32) << 8)
            | ((data[pos + 2] as u32) << 16)
            | ((data[pos + 3] as u32) << 24);
        let slot = (word.wrapping_mul(2654435761) >> 20) as usize;
        let previous = table[slot];
        table[slot] = (pos + 1) as u32;
        if previous == 0 {
            pos += 1;
            continue;
        }
        let candidate = (previous - 1) as usize;
        let offset = pos - candidate;
        if offset > 65535 || data[candidate..candidate + 4] != data[pos..pos + 4] {
            pos += 1;
            continue;
        }
        let start = pos;
        let mut len = 4;
        while pos + len < n - 5 && data[candidate + len] == data[pos + len] {
            len += 1;
        }
        pos += len;
        let lit = start - anchor;
        let extra = len - 4;
        out.push(((lit.min(15) << 4) | extra.min(15)) as u8);
        if lit >= 15 {
            ext(out, lit - 15);
        }
        out.extend_from_slice(&data[anchor..start]);
        out.push(offset as u8);
        out.push((offset >> 8) as u8);
        if extra >= 15 {
            ext(out, extra - 15);
        }
        anchor = pos;
    }
    let lit = n - anchor;
    out.push((lit.min(15) << 4) as u8);
    if lit >= 15 {
        ext(out, lit - 15);
    }
    out.extend_from_slice(&data[anchor..]);
}
fn decompress(data: &[u8], out: &mut Vec<u8>) -> bool {
    out.clear();
    let (mut p, n) = (0, data.len());
    while p < n {
        let token = data[p];
        p += 1;
        let mut lit = (token >> 4) as usize;
        if lit == 15 {
            loop {
                if p == n {
                    return false;
                }
                let x = data[p] as usize;
                p += 1;
                lit += x;
                if x != 255 {
                    break;
                }
            }
        }
        if lit > n - p {
            return false;
        }
        out.extend_from_slice(&data[p..p + lit]);
        p += lit;
        if p == n {
            return true;
        }
        if n - p < 2 {
            return false;
        }
        let offset = data[p] as usize | ((data[p + 1] as usize) << 8);
        p += 2;
        if offset == 0 || offset > out.len() {
            return false;
        }
        let mut len = (token as usize & 15) + 4;
        if len == 19 {
            loop {
                if p == n {
                    return false;
                }
                let x = data[p] as usize;
                p += 1;
                len += x;
                if x != 255 {
                    break;
                }
            }
        }
        for _ in 0..len {
            let v = out[out.len() - offset];
            out.push(v);
        }
    }
    true
}
fn main() {
    let a: Vec<_> = env::args().collect();
    if a.len() != 6 && a.len() != 7 {
        process::exit(2);
    }
    let op: usize = a[2].parse().unwrap();
    let warm: usize = a[3].parse().unwrap();
    let samples: usize = a[4].parse().unwrap();
    if op > 3 || samples == 0 {
        process::exit(2);
    }
    let data = fs::read(&a[1]).unwrap();
    let (mut compressed, mut output) = (Vec::new(), Vec::new());
    let mut times = Vec::new();
    let mut digest = String::new();
    for i in 0..warm + samples {
        let start = Instant::now();
        let h = match op {
            0 => sha256(&data),
            1 => [crc32(&data), 0, 0, 0, 0, 0, 0, 0],
            2 => [fnv1a(&data), 0, 0, 0, 0, 0, 0, 0],
            _ => {
                compress(&data, &mut compressed);
                if !decompress(&compressed, &mut output) {
                    process::exit(2);
                }
                [0; 8]
            }
        };
        let ns = start.elapsed().as_nanos();
        if op == 3 {
            if output != data {
                eprintln!("roundtrip mismatch");
                process::exit(2);
            }
        } else {
            digest = h[..if op == 0 { 8 } else { 1 }]
                .iter()
                .map(|x| format!("{x:08x}"))
                .collect();
            if digest != a[5] {
                eprintln!("digest mismatch: {digest}");
                process::exit(2);
            }
        }
        if i >= warm {
            times.push(ns.to_string());
        }
    }
    if op == 3 && a.len() == 7 {
        fs::write(&a[6], compressed).unwrap();
    }
    println!(
        "{{\"digest\":\"{}\",\"ns_per_step\":[{}]}}",
        digest,
        times.join(",")
    );
}
