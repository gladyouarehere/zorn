// Time the pinned AWFY Richards scheduler with its requested idle count.
const path = require('path');
const warmup = Number(process.argv[3]), samples = Number(process.argv[4]);
const expected = Number(process.argv[5]);
if (!Number.isInteger(warmup) || warmup < 0 || !Number.isInteger(samples) || samples < 1)
  throw new Error('invalid iteration count');
const richards = require(path.resolve(process.argv[2])).newInstance();
function kernel() {
  const result = richards.benchmark();
  if (result !== expected) throw new Error(`Richards oracle mismatch: ${result}`);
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
