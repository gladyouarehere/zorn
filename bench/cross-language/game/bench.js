'use strict';
const fs = require('fs');
const SEED = 0x12345678;
const fixtures = [ [ 3, 2, 3, 2, 4, 1, 4, 1 ], [ 3, 3, 2, 4, 2, 4 ] ];
function move(mask, col) {
    const shift = BigInt(col * 7);
    return (mask + (1n << shift)) & (63n << shift);
}
function won(b) {
    for (const shift of [1n, 7n, 6n, 8n]) {
        const m = b & (b >> shift);
        if ((m & (m >> (2n * shift))) !== 0n)
            return true;
    }
    return false;
}
function play(b, bit) { return {cur : b.opp, opp : b.cur | bit, mask : b.mask | bit}; }
function initial(fixture) {
    let b = {cur : 0n, opp : 0n, mask : 0n};
    for (const c of fixtures[fixture])
        b = play(b, move(b.mask, c));
    return b;
}
function hasMove(mask) {
    for (let c = 0; c < 7; c++)
        if (move(mask, c) !== 0n)
            return true;
    return false;
}
function alphaBeta(depth, fixture, out) {
    const b = initial(fixture);
    out.nodes = 1;
    function search(b, d, alpha, beta) {
        out.nodes++;
        if (!d)
            return 0;
        let best = -9999;
        for (let c = 0; c < 7; c++) {
            const bit = move(b.mask, c);
            if (bit === 0n)
                continue;
            const v = won(b.cur | bit) ? 100 + d : -search(play(b, bit), d - 1, -beta, -alpha);
            if (v > best)
                best = v;
            if (v > alpha)
                alpha = v;
            if (alpha >= beta)
                break;
        }
        return best === -9999 ? 0 : best;
    }
    let best = -10000;
    for (let c = 0; c < 7; c++) {
        const bit = move(b.mask, c);
        const v = bit === 0n         ? -9999
                  : won(b.cur | bit) ? 100 + depth
                                     : -search(play(b, bit), depth - 1, -10000, 10000);
        out.scores[c] = v;
        if (v > best) {
            best = v;
            out.best = c;
        }
    }
}
function next(seed) { return (Math.imul(seed, 1664525) + 1013904223) >>> 0; }
function mcts(iterations, fixture, out) {
    const tree = [ {
        b : initial(fixture),
        parent : 0,
        child : Array(7).fill(0),
        visits : 0,
        points : 0,
        depth : 0,
        terminal : 0
    } ];
    let seed = SEED;
    for (let i = 0; i < iterations; i++) {
        let idx = 0;
        while (!tree[idx].terminal) {
            const n = tree[idx];
            let col;
            for (col = 0; col < 7; col++) {
                const bit = move(n.b.mask, col);
                if (bit !== 0n && !n.child[col]) {
                    const b = play(n.b, bit);
                    const terminal = won(n.b.cur | bit) ? (n.depth % 2 ? 1 : 3) : (!hasMove(b.mask) ? 2 : 0);
                    n.child[col] = tree.length;
                    tree.push({
                        b,
                        parent : idx,
                        child : Array(7).fill(0),
                        visits : 0,
                        points : 0,
                        depth : n.depth + 1,
                        terminal
                    });
                    idx = n.child[col];
                    break;
                }
            }
            if (col < 7)
                break;
            let best = 0, chosen = 0;
            for (col = 0; col < 7; col++) {
                const child = tree[n.child[col]];
                if (!child)
                    continue;
                const gain = n.depth % 2 ? 2 * child.visits - child.points : child.points;
                const value =
                    Math.floor(gain * 1000000 / child.visits) + Math.floor(n.visits * 1000000 / child.visits);
                if (!chosen || value > best) {
                    best = value;
                    chosen = n.child[col];
                }
            }
            idx = chosen;
        }
        let points;
        if (tree[idx].terminal)
            points = tree[idx].terminal - 1;
        else {
            let b = tree[idx].b, depth = tree[idx].depth;
            for (;;) {
                let count = 0;
                for (let c = 0; c < 7; c++)
                    if (move(b.mask, c) !== 0n)
                        count++;
                if (!count) {
                    points = 1;
                    break;
                }
                seed = next(seed);
                let selected = seed % count, bit = 0n;
                for (let c = 0; c < 7; c++) {
                    bit = move(b.mask, c);
                    if (bit !== 0n) {
                        if (selected === 0)
                            break;
                        selected--;
                    }
                }
                if (won(b.cur | bit)) {
                    points = depth % 2 ? 0 : 2;
                    break;
                }
                b = play(b, bit);
                depth++;
            }
        }
        for (;;) {
            tree[idx].visits++;
            tree[idx].points += points;
            if (!idx)
                break;
            idx = tree[idx].parent;
        }
    }
    out.nodes = tree.length;
    let best = 0;
    for (let c = 0; c < 7; c++) {
        const child = tree[tree[0].child[c]];
        if (child) {
            out.visits[c] = child.visits;
            out.points[c] = child.points;
        }
        if (out.visits[c] > best) {
            best = out.visits[c];
            out.best = c;
        }
    }
}
function life(generations, size) {
    const stride = size / 32, len = stride * size;
    let a = new Uint32Array(len), b = new Uint32Array(len), seed = SEED;
    for (let i = 0; i < len; i++) {
        seed = next(seed);
        a[i] = seed;
    }
    for (let gen = 0; gen < generations; gen++) {
        for (let y = 0; y < size; y++)
            for (let x = 0; x < stride; x++) {
                const i = y * stride + x, above = y ? a[i - stride] : 0, center = a[i],
                      below = y + 1 < size ? a[i + stride] : 0;
                const m = [
                    (above << 1) | (y && x ? a[i - stride - 1] >>> 31 : 0), above,
                    (above >>> 1) | (y && x + 1 < stride ? a[i - stride + 1] << 31 : 0),
                    (center << 1) | (x ? a[i - 1] >>> 31 : 0),
                    (center >>> 1) | (x + 1 < stride ? a[i + 1] << 31 : 0),
                    (below << 1) | (y + 1 < size && x ? a[i + stride - 1] >>> 31 : 0), below,
                    (below >>> 1) | (y + 1 < size && x + 1 < stride ? a[i + stride + 1] << 31 : 0)
                ];
                let ones = 0, twos = 0, fours = 0, eights = 0;
                for (const word of m) {
                    const c1 = ones & word;
                    ones ^= word;
                    const c2 = twos & c1;
                    twos ^= c1;
                    const c3 = fours & c2;
                    fours ^= c2;
                    eights ^= c3;
                }
                b[i] = twos & ~fours & ~eights & (ones | center);
            }
        [a, b] = [ b, a ];
    }
    return a;
}
const mode = Number(process.argv[2]), amount = Number(process.argv[3]), parameter = Number(process.argv[4]);
const out = {
    nodes : 0,
    best : 0,
    scores : Array(7).fill(0),
    visits : Array(7).fill(0),
    points : Array(7).fill(0)
};
const start = process.hrtime.bigint();
let grid;
if (mode === 0)
    alphaBeta(amount, parameter, out);
else if (mode === 1)
    mcts(amount, parameter, out);
else
    grid = life(amount, parameter);
out.elapsed_ns = Number(process.hrtime.bigint() - start);
if (mode === 2) {
    const bytes = Buffer.alloc(grid.length * 4);
    for (let i = 0; i < grid.length; i++)
        bytes.writeUInt32LE(grid[i], i * 4);
    fs.writeFileSync(process.argv[5], bytes);
}
console.log(JSON.stringify(out));
