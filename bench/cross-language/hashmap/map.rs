use std::collections::HashMap;
use std::time::Instant;

fn fingerprint(map: &HashMap<String, u64>) -> u32 {
    map.iter().fold(0u32, |sum, (key, value)| {
        let h = key.bytes().fold(2166136261u32, |h, c| (h ^ u32::from(c)).wrapping_mul(16777619));
        sum.wrapping_add(h ^ *value as u32)
    })
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    assert_eq!(args.len(), 3);
    let n: usize = args[1].parse().unwrap();
    let op: u32 = args[2].parse().unwrap();
    assert!(n > 0 && n < 1000000 && op <= 8);
    let keys: Vec<String> = (0..n * 2).map(|i| format!("{i:08x}")).collect();
    let mut bands = 0;
    let mut bound = 1;
    while bound <= n { bands += 1; bound *= 2; }
    let mut random = 1u32;
    let ranks: Vec<usize> = (0..(n + 1) / 2).map(|_| {
        random = random.wrapping_mul(1664525).wrapping_add(1013904223);
        let band = (random >> 8) % bands;
        random = random.wrapping_mul(1664525).wrapping_add(1013904223);
        let width = 1usize << band;
        (width - 1 + (random >> 8) as usize % width) % n
    }).collect();
    let mut map: HashMap<String, u64> = HashMap::new();
    if op != 0 && op != 8 {
        for i in 0..n { map.insert(keys[i].clone(), i as u64 + 1); }
    }
    let mut result = 0u32;
    let start = Instant::now();
    match op {
        0 | 8 => {
            if op == 8 { map.reserve(n); }
            for i in 0..n { map.insert(keys[i].clone(), i as u64 + 1); result = result.wrapping_add(1); }
        },
        1 => for i in 0..n { result = result.wrapping_add(map[keys[i].as_str()] as u32); },
        2 => for i in 0..n { result += u32::from(!map.contains_key(keys[n + i].as_str())); },
        3 => for i in 0..n {
            let rank = ranks[i / 2];
            if i % 2 == 0 { result = result.wrapping_add(map[keys[rank].as_str()] as u32); }
            else { result += u32::from(!map.contains_key(keys[n + rank].as_str())); }
        },
        4 => for i in 0..n {
            let value = map.get_mut(keys[i].as_str()).unwrap(); *value += 1;
            result = result.wrapping_add(*value as u32);
        },
        5 => for i in 0..n {
            assert!(map.remove(keys[i].as_str()).is_some());
            assert!(map.insert(keys[i].clone(), i as u64 + 2).is_none());
            result += 1;
        },
        6 => for i in 0..n { result += u32::from(map.remove(keys[i].as_str()).is_some()); },
        7 => result = fingerprint(&map),
        _ => unreachable!(),
    }
    let ns = start.elapsed().as_nanos();
    assert_eq!(map.len(), if op == 6 { 0 } else { n });
    println!("{{\"result\":{result},\"fingerprint\":{},\"ns\":{ns}}}", fingerprint(&map));
}
