'use strict';
const fs = require('fs');
class Node {
    constructor(left, right) {
        this.left = left;
        this.right = right;
    }
    check() { return this.left === null ? 1 : 1 + this.left.check() + this.right.check(); }
}
function makeTree(depth) {
    return depth === 0 ? new Node(null, null) : new Node(makeTree(depth - 1), makeTree(depth - 1));
}
function fasta(size, t) {
    const n = Math.floor(size / 10), lengths = [ 2 * n, 3 * n, size - 5 * n ];
    const headers = [ 543, 565, 590 ], lens = [ 22, 25, 30 ];
    const out = Buffer.allocUnsafe(size + Math.floor(size / 60) + 256);
    let p = 0, seed = 42;
    const ip = [ .27, .12, .12, .27, .02, .02, .02, .02, .02, .02, .02, .02, .02, .02, .02 ];
    const hp = [ .3029549426680, .1979883004921, .1975473066391, .3015094502008 ];
    let sum = 0;
    const iub = ip.map(x => sum += x);
    sum = 0;
    const homo = hp.map(x => sum += x);
    const ib = Buffer.from('acgtBDHKMNRSVWY'), hb = Buffer.from('acgt');
    for (let r = 0; r < 3; r++) {
        t.copy(out, p, headers[r], headers[r] + lens[r]);
        p += lens[r];
        for (let i = 0; i < lengths[r]; i++) {
            let base;
            if (!r)
                base = t[i % 287];
            else {
                seed = (seed * 3877 + 29573) % 139968;
                const random = seed / 139968.0;
                let index = 0;
                if (r === 1) {
                    while (index < 14 && random >= iub[index])
                        index++;
                    base = ib[index];
                } else {
                    while (index < 3 && random >= homo[index])
                        index++;
                    base = hb[index];
                }
            }
            out[p++] = base;
            if (i % 60 === 59)
                out[p++] = 10;
        }
        if (lengths[r] % 60)
            out[p++] = 10;
    }
    return out.subarray(0, p);
}
function reverse(input, t) {
    const out = Buffer.allocUnsafe(input.length + Math.floor(input.length / 60) + 256);
    let pos = 0, p = 0;
    while (pos < input.length) {
        if (input[pos] !== 62)
            throw Error('invalid FASTA');
        while (pos < input.length) {
            const c = input[pos++];
            out[p++] = c;
            if (c === 10)
                break;
        }
        const start = pos;
        while (pos < input.length && input[pos] !== 62)
            pos++;
        let cursor = pos, line = 0;
        while (cursor > start) {
            const c = input[--cursor];
            if (c !== 10 && c !== 13) {
                const other = t[287 + c];
                if (!other)
                    throw Error('invalid base');
                out[p++] = other;
                if (++line === 60) {
                    out[p++] = 10;
                    line = 0;
                }
            }
        }
        if (line)
            out[p++] = 10;
    }
    return out.subarray(0, p);
}
function read(path) {
    const fd = fs.openSync(path, 'r'), blocks = [];
    try {
        for (;;) {
            const b = Buffer.allocUnsafe(65536), n = fs.readSync(fd, b, 0, b.length, null);
            if (n === 0)
                break;
            blocks.push(b.subarray(0, n));
        }
    } finally {
        fs.closeSync(fd);
    }
    return Buffer.concat(blocks);
}
if (process.argv.length !== 7)
    throw Error('usage: op size tables input');
const op = Number(process.argv[2]), n = Number(process.argv[3]);
const iterations = Number(process.argv[6]);
if (!Number.isInteger(iterations) || iterations < 1)
    throw Error('invalid iterations');
if (op === 0) {
    console.log(makeTree(n + 1).check());
    const retained = makeTree(n);
    console.log(retained.check());
    for (let i = 0; i < iterations; i++)
        console.log(makeTree(n).check());
    console.log(retained.check());
} else {
    const t = read(process.argv[4]);
    if (t.length !== 620)
        throw Error('bad tables');
    let data;
    if (op === 1)
        data = fasta(n, t);
    else if (op === 2)
        data = reverse(read(process.argv[5]), t);
    else
        throw Error('invalid operation');
    fs.writeFileSync(1, data);
}
