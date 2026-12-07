'use strict';
function fingerprint(map) {
    let sum = 0;
    for (const [key, value] of map) {
        let hash = 2166136261;
        for (let i = 0; i < key.length; i++) hash = Math.imul(hash ^ key.charCodeAt(i), 16777619) >>> 0;
        sum = (sum + ((hash ^ value) >>> 0)) >>> 0;
    }
    return sum;
}
const n = Number(process.argv[2]), op = Number(process.argv[3]);
if (!Number.isInteger(n) || n <= 0 || n >= 1000000 || !Number.isInteger(op) || op < 0 || op > 7) throw Error('invalid input');
const keys = Array.from({length: n * 2}, (_, i) => i.toString(16).padStart(8, '0'));
let bands = 0;
for (let bound = 1; bound <= n; bound *= 2) bands++;
let random = 1;
const ranks = [];
for (let i = 0; i < Math.floor((n + 1) / 2); i++) {
    random = (Math.imul(random, 1664525) + 1013904223) >>> 0;
    const band = (random >>> 8) % bands;
    random = (Math.imul(random, 1664525) + 1013904223) >>> 0;
    const width = 2 ** band;
    ranks.push((width - 1 + (random >>> 8) % width) % n);
}
const map = new Map();
if (op !== 0) for (let i = 0; i < n; i++) map.set(keys[i], i + 1);
let result = 0;
const start = process.hrtime.bigint();
switch (op) {
case 0: for (let i = 0; i < n; i++) { map.set(keys[i], i + 1); result++; } break;
case 1: for (let i = 0; i < n; i++) result = (result + map.get(keys[i])) >>> 0; break;
case 2: for (let i = 0; i < n; i++) if (!map.has(keys[n + i])) result++; break;
case 3:
    for (let i = 0; i < n; i++) {
        const rank = ranks[Math.floor(i / 2)];
        if (i % 2 === 0) result = (result + map.get(keys[rank])) >>> 0;
        else if (!map.has(keys[n + rank])) result = (result + 1) >>> 0;
    }
    break;
case 4:
    for (let i = 0; i < n; i++) { const value = map.get(keys[i]) + 1; map.set(keys[i], value); result = (result + value) >>> 0; }
    break;
case 5:
    for (let i = 0; i < n; i++) { if (!map.delete(keys[i])) throw Error('churn'); map.set(keys[i], i + 2); result++; }
    break;
case 6: for (let i = 0; i < n; i++) if (map.delete(keys[i])) result++; break;
case 7: result = fingerprint(map); break;
}
const ns = Number(process.hrtime.bigint() - start);
if (map.size !== (op === 6 ? 0 : n)) throw Error('incorrect size');
console.log(JSON.stringify({result, fingerprint: fingerprint(map), ns}));
