'use strict';
// Matched single-threaded Benchmarks Game kernels and timing adapter.
function fannkuch(n) {
  const perm = Array.from({length: n}, (_, i) => i), work = new Array(n), count = new Array(n).fill(0);
  let r = n, maximum = 0, sum = 0, positive = true;
  for (;;) {
    while (r > 1) { count[r - 1] = r; --r; }
    for (let i = 0; i < n; ++i) work[i] = perm[i];
    let flips = 0;
    while (work[0] !== 0) {
      for (let l = 0, h = work[0]; l < h; ++l, --h) { const t = work[l]; work[l] = work[h]; work[h] = t; }
      ++flips;
    }
    maximum = Math.max(maximum, flips); sum += positive ? flips : -flips;
    for (;;) {
      if (r === n) return (sum + 1) * 128 + maximum;
      const first = perm[0];
      for (let i = 0; i < r; ++i) perm[i] = perm[i+1];
      perm[r] = first;
      if (--count[r] !== 0) break;
      ++r;
    }
    positive = !positive;
  }
}
function product(src, dst, transpose) {
  const n = src.length;
  for (let i = 0; i < n; ++i) {
    let sum = 0;
    for (let j = 0; j < n; ++j) {
      const k = i+j, d = (k*(k+1))/2 + (transpose ? j : i) + 1;
      sum += src[j] / d;
    }
    dst[i] = sum;
  }
}
function spectral(n) {
  const u = new Float64Array(n).fill(1), v = new Float64Array(n), tmp = new Float64Array(n);
  for (let i = 0; i < 10; ++i) {
    product(u,tmp,false); product(tmp,v,true); product(v,tmp,false); product(tmp,u,true);
  }
  let uv = 0, vv = 0;
  for (let i = 0; i < n; ++i) { uv += u[i]*v[i]; vv += v[i]*v[i]; }
  return Math.floor(Math.sqrt(uv/vv)*1e9 + 0.5);
}
const [name, size, oracle, warmupArg, sampleArg] = process.argv.slice(2);
const n = Number(size), expected = Number(oracle), warmup = Number(warmupArg), samples = Number(sampleArg);
if (!Number.isInteger(n) || !((name === 'fannkuch' && n >= 1 && n <= 12) ||
    (name === 'spectral' && n >= 1 && n <= 5500))) throw new Error('invalid workload/size');
if (!Number.isInteger(warmup) || warmup < 0 || !Number.isInteger(samples) || samples < 1) throw new Error('invalid counts');
let result = 0;
const times = [];
for (let i = -warmup; i < samples; ++i) {
  const start = process.hrtime.bigint();
  result = name === 'fannkuch' ? fannkuch(n) : spectral(n);
  const elapsed = Number(process.hrtime.bigint() - start);
  if (result !== expected) throw new Error(`oracle mismatch: got ${result} expected ${expected}`);
  if (i >= 0) times.push(elapsed);
}
console.log(JSON.stringify({result, ns_per_step: times}));
