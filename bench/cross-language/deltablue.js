// Time the pinned AWFY DeltaBlue constraint solver at a requested size.
const path = require('path');
const size = Number(process.argv[3]);
const warmup = Number(process.argv[4]);
const samples = Number(process.argv[5]);
const expected = Number(process.argv[6]);
if (!Number.isInteger(size) || size < 1 || !Number.isInteger(warmup) || warmup < 0 ||
    !Number.isInteger(samples) || samples < 1) {
  throw new Error('invalid size or iteration count');
}
const deltablue = require(path.resolve(process.argv[2])).newInstance();
function kernel() {
  const result = deltablue.runVerified(size);
  if (result !== expected) {
    throw new Error(`DeltaBlue oracle mismatch: ${result} !== ${expected}`);
  }
  return result;
}
const first = kernel();
for (let i = 0; i < warmup; i++) kernel();
const times = [];
let last;
for (let i = 0; i < samples; i++) {
  const start = process.hrtime.bigint();
  last = kernel();
  times.push(Number(process.hrtime.bigint() - start));
}
console.log(JSON.stringify({result: first, result_final: last, ns_per_step: times}));
