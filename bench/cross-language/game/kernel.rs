#[repr(C)]
pub struct ResultData {
    nodes: u64,
    best: i32,
    scores: [i32; 7],
    visits: [u32; 7],
    points: [u32; 7],
    grid: *mut u32,
    grid_len: usize,
}
#[derive(Copy, Clone, Default)]
struct Board {
    cur: u64,
    opp: u64,
    mask: u64,
}
fn mv(mask: u64, c: usize) -> u64 {
    (mask + (1u64 << (c * 7))) & (63u64 << (c * 7))
}
fn won(b: u64) -> bool {
    [1, 7, 6, 8].iter().any(|s| {
        let m = b & (b >> s);
        m & (m >> (2 * s)) != 0
    })
}
fn play(b: Board, bit: u64) -> Board {
    Board {
        cur: b.opp,
        opp: b.cur | bit,
        mask: b.mask | bit,
    }
}
fn initial(f: usize) -> Board {
    let positions: [&[usize]; 2] = [&[3, 2, 3, 2, 4, 1, 4, 1], &[3, 3, 2, 4, 2, 4]];
    let mut b = Board::default();
    for &c in positions[f] {
        b = play(b, mv(b.mask, c));
    }
    b
}
fn search(b: Board, d: u32, mut alpha: i32, beta: i32, nodes: &mut u64) -> i32 {
    *nodes += 1;
    if d == 0 {
        return 0;
    }
    let mut best = -9999;
    for c in 0..7 {
        let bit = mv(b.mask, c);
        if bit == 0 {
            continue;
        }
        let v = if won(b.cur | bit) {
            100 + d as i32
        } else {
            -search(play(b, bit), d - 1, -beta, -alpha, nodes)
        };
        best = best.max(v);
        alpha = alpha.max(v);
        if alpha >= beta {
            break;
        }
    }
    if best == -9999 { 0 } else { best }
}
fn alphabeta(depth: u32, fixture: usize, out: &mut ResultData) {
    let b = initial(fixture);
    out.nodes = 1;
    let mut best = -10000;
    for c in 0..7 {
        let bit = mv(b.mask, c);
        let v = if bit == 0 {
            -9999
        } else if won(b.cur | bit) {
            100 + depth as i32
        } else {
            -search(play(b, bit), depth - 1, -10000, 10000, &mut out.nodes)
        };
        out.scores[c] = v;
        if v > best {
            best = v;
            out.best = c as i32;
        }
    }
}
#[derive(Clone, Default)]
struct Node {
    b: Board,
    parent: usize,
    child: [usize; 7],
    visits: u32,
    points: u32,
    depth: u32,
    terminal: u32,
}
fn next(seed: &mut u32) -> u32 {
    *seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
    *seed
}
fn has_move(mask: u64) -> bool {
    (0..7).any(|c| mv(mask, c) != 0)
}
fn mcts(iterations: u32, fixture: usize, out: &mut ResultData) {
    let mut tree = Vec::with_capacity(iterations as usize + 1);
    tree.push(Node {
        b: initial(fixture),
        ..Node::default()
    });
    let mut seed = 0x12345678;
    for _ in 0..iterations {
        let mut idx = 0usize;
        while tree[idx].terminal == 0 {
            let mut expanded = false;
            for col in 0..7 {
                let n = &tree[idx];
                let bit = mv(n.b.mask, col);
                if bit != 0 && n.child[col] == 0 {
                    let b = play(n.b, bit);
                    let depth = n.depth;
                    let terminal = if won(n.b.cur | bit) {
                        if depth % 2 != 0 { 1 } else { 3 }
                    } else if !has_move(b.mask) {
                        2
                    } else {
                        0
                    };
                    let child = tree.len();
                    tree[idx].child[col] = child;
                    tree.push(Node {
                        b,
                        parent: idx,
                        depth: depth + 1,
                        terminal,
                        ..Node::default()
                    });
                    idx = child;
                    expanded = true;
                    break;
                }
            }
            if expanded {
                break;
            }
            let n = &tree[idx];
            let mut best = 0u64;
            let mut chosen = 0usize;
            for col in 0..7 {
                let child = n.child[col];
                if child == 0 {
                    continue;
                }
                let x = &tree[child];
                let gain = if n.depth % 2 != 0 {
                    2 * x.visits - x.points
                } else {
                    x.points
                };
                let value = gain as u64 * 1000000 / x.visits as u64
                    + n.visits as u64 * 1000000 / x.visits as u64;
                if chosen == 0 || value > best {
                    best = value;
                    chosen = child;
                }
            }
            idx = chosen;
        }
        let points = if tree[idx].terminal != 0 {
            tree[idx].terminal - 1
        } else {
            let mut b = tree[idx].b;
            let mut depth = tree[idx].depth;
            loop {
                let count = (0..7).filter(|&c| mv(b.mask, c) != 0).count() as u32;
                if count == 0 {
                    break 1;
                }
                let mut selected = next(&mut seed) % count;
                let mut bit = 0;
                for c in 0..7 {
                    bit = mv(b.mask, c);
                    if bit != 0 {
                        if selected == 0 {
                            break;
                        }
                        selected -= 1;
                    }
                }
                if won(b.cur | bit) {
                    break if depth % 2 != 0 { 0 } else { 2 };
                }
                b = play(b, bit);
                depth += 1;
            }
        };
        loop {
            tree[idx].visits += 1;
            tree[idx].points += points;
            if idx == 0 {
                break;
            }
            idx = tree[idx].parent;
        }
    }
    out.nodes = tree.len() as u64;
    let mut best = 0;
    for c in 0..7 {
        let child = tree[0].child[c];
        if child != 0 {
            out.visits[c] = tree[child].visits;
            out.points[c] = tree[child].points;
        }
        if out.visits[c] > best {
            best = out.visits[c];
            out.best = c as i32;
        }
    }
}
fn life(generations: u32, size: usize, out: &mut ResultData) {
    let stride = size / 32;
    let len = stride * size;
    let mut a = vec![0u32; len];
    let mut b = vec![0u32; len];
    let mut seed = 0x12345678;
    for x in &mut a {
        *x = next(&mut seed);
    }
    for _ in 0..generations {
        for y in 0..size {
            for x in 0..stride {
                let i = y * stride + x;
                let above = if y > 0 { a[i - stride] } else { 0 };
                let center = a[i];
                let below = if y + 1 < size { a[i + stride] } else { 0 };
                let m = [
                    (above << 1)
                        | if y > 0 && x > 0 {
                            a[i - stride - 1] >> 31
                        } else {
                            0
                        },
                    above,
                    (above >> 1)
                        | if y > 0 && x + 1 < stride {
                            a[i - stride + 1] << 31
                        } else {
                            0
                        },
                    (center << 1) | if x > 0 { a[i - 1] >> 31 } else { 0 },
                    (center >> 1) | if x + 1 < stride { a[i + 1] << 31 } else { 0 },
                    (below << 1)
                        | if y + 1 < size && x > 0 {
                            a[i + stride - 1] >> 31
                        } else {
                            0
                        },
                    below,
                    (below >> 1)
                        | if y + 1 < size && x + 1 < stride {
                            a[i + stride + 1] << 31
                        } else {
                            0
                        },
                ];
                let (mut ones, mut twos, mut fours, mut eights) = (0, 0, 0, 0);
                for word in m {
                    let c1 = ones & word;
                    ones ^= word;
                    let c2 = twos & c1;
                    twos ^= c1;
                    let c3 = fours & c2;
                    fours ^= c2;
                    eights ^= c3;
                }
                b[i] = twos & !fours & !eights & (ones | center);
            }
        }
        std::mem::swap(&mut a, &mut b);
    }
    let boxed = a.into_boxed_slice();
    out.grid_len = boxed.len();
    out.grid = Box::into_raw(boxed) as *mut u32;
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn run_kernel(
    mode: u32,
    amount: u32,
    parameter: u32,
    out: *mut ResultData,
) -> i32 {
    let out = unsafe { &mut *out };
    match mode {
        0 => alphabeta(amount, parameter as usize, out),
        1 => mcts(amount, parameter as usize, out),
        _ => life(amount, parameter as usize, out),
    }
    0
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn free_grid(grid: *mut u32, len: usize) {
    if !grid.is_null() {
        unsafe {
            drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(grid, len)));
        }
    }
}
