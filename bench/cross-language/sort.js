'use strict';
const fs = require('fs');

function quick(a, lo, hi) {
  if (hi - lo < 2) return;
  const pivot = a[lo + Math.floor((hi - lo) / 2)];
  let lt = lo, i = lo, gt = hi;
  while (i < gt) {
    if (a[i] < pivot) { [a[lt], a[i]] = [a[i], a[lt]]; lt++; i++; }
    else if (a[i] > pivot) { gt--; [a[i], a[gt]] = [a[gt], a[i]]; }
    else i++;
  }
  quick(a, lo, lt);
  quick(a, gt, hi);
}
function mergeSort(a, b) {
  const n = a.length;
  for (let width = 1; width < n; width *= 2) {
    for (let start = 0; start < n;) {
      const mid = Math.min(start + width, n), end = Math.min(mid + width, n);
      let left = start, right = mid, out = start;
      while (left < mid && right < end) b[out++] = a[left] <= a[right] ? a[left++] : a[right++];
      while (left < mid) b[out++] = a[left++];
      while (right < end) b[out++] = a[right++];
      start = end;
    }
    [a, b] = [b, a];
  }
  return a;
}
function sift(a, root, end) {
  while (root * 2 + 1 < end) {
    let child = root * 2 + 1;
    if (child + 1 < end && a[child] < a[child + 1]) child++;
    if (a[root] >= a[child]) return;
    [a[root], a[child]] = [a[child], a[root]]; root = child;
  }
}
function heapSort(a) {
  for (let start = Math.floor(a.length / 2); start > 0;) sift(a, --start, a.length);
  for (let end = a.length; end > 1;) { --end; [a[0], a[end]] = [a[end], a[0]]; sift(a, 0, end); }
}
function radixSort(a, b, text) {
  for (let p = 0; p < (text ? 10 : 4); p++) {
    const count = new Array(256).fill(0);
    const digit = x => text ? x.charCodeAt(9 - p) : ((x + 2147483648) >>> (p * 8)) & 255;
    for (const x of a) count[digit(x)]++;
    let pos = 0;
    for (let d = 0; d < 256; d++) { const len = count[d]; count[d] = pos; pos += len; }
    for (const x of a) { const d = digit(x); b[count[d]++] = x; }
    [a, b] = [b, a];
  }
  return a;
}
function searches(a, answers, text) {
  const n = a.length;
  for (let q = 0; q < n; q++) {
    const key = q % 2 === 0 ? a[(q * 7919) % n] : text ? '~~~~~~~~~~' : 2147483648;
    let lo = 0, hi = n;
    while (lo < hi) { const mid = lo + Math.floor((hi - lo) / 2); if (a[mid] < key) lo = mid + 1; else hi = mid; }
    answers[q] = lo;
  }
}
function verify(a, answers, text, expected) {
  let xor = 0, sum = 0;
  for (let i = 0; i < a.length; i++) {
    if (i && a[i - 1] > a[i]) throw Error(`not sorted at ${i}`);
    let h = 2166136261;
    if (text) {
      for (let j = 0; j < a[i].length; j++) h = Math.imul(h ^ a[i].charCodeAt(j), 16777619) >>> 0;
    } else {
      if (!Number.isInteger(a[i]) || a[i] < -2147483648 || a[i] > 2147483647) throw Error('integer outside input range');
      const key = a[i] + 2147483648;
      for (let j = 0; j < 4; j++) h = Math.imul(h ^ ((key >>> (j * 8)) & 255), 16777619) >>> 0;
    }
    xor = (xor ^ h) >>> 0;
    sum = (sum + h) >>> 0;
    if (answers) {
      const v = answers[i];
      if (i % 2) { if (v !== a.length) throw Error('missing key found'); }
      else {
        const key = a[(i * 7919) % a.length];
        if (v >= a.length || a[v] !== key || (v && a[v - 1] >= key)) throw Error('invalid lower bound');
      }
    }
  }
  const actual = ((BigInt(xor) << 32n) | BigInt(sum)).toString();
  if (actual !== expected) throw Error(`permutation mismatch: ${actual} != ${expected}`);
}
const [kind, algorithm, path, warm, samples, expected] = process.argv.slice(2);
const text = kind === 'string';
const source = fs.readFileSync(path, 'utf8').trimEnd().split('\n').map(x => text ? x : Number(x));
const n = source.length, times = [];
for (let iteration = 0; iteration < Number(warm) + Number(samples); iteration++) {
  let a = source.slice(), b = new Array(n), answers = algorithm === 'binary_search' ? new Array(n) : null;
  const start = process.hrtime.bigint();
  if (algorithm === 'quicksort') quick(a, 0, n);
  else if (algorithm === 'mergesort') a = mergeSort(a, b);
  else if (algorithm === 'heapsort') heapSort(a);
  else if (algorithm === 'radix') a = radixSort(a, b, text);
  else if (algorithm === 'binary_search') searches(a, answers, text);
  else throw Error('unknown algorithm');
  const elapsed = Number(process.hrtime.bigint() - start);
  verify(a, answers, text, expected);
  if (iteration >= Number(warm)) times.push(elapsed);
}
console.log(JSON.stringify({checksum: expected, ns_per_step: times}));
