// Times the unmodified Are We Fast Yet? Bounce implementation.
const path = require('path');
const [upstream, warmupArg, samplesArg] = process.argv.slice(2);
const warmup = Number(warmupArg);
const samples = Number(samplesArg);
if (!Number.isInteger(warmup) || warmup < 0 || !Number.isInteger(samples) || samples < 1) {
  throw new Error('invalid iteration count');
}
const { newInstance } = require(path.join(upstream, 'bounce.js'));
const bounce = newInstance();

function check(result) {
  if (result !== 1331) throw new Error(`Bounce oracle mismatch: ${result}`);
}

const first = bounce.benchmark();
check(first);
for (let i = 0; i < warmup; i++) check(bounce.benchmark());
const times = [];
let last = first;
for (let i = 0; i < samples; i++) {
  const start = process.hrtime.bigint();
  last = bounce.benchmark();
  const elapsed = process.hrtime.bigint() - start;
  check(last);
  times.push(Number(elapsed));
}
console.log(JSON.stringify({ result: first, result_final: last, ns_per_step: times }));
