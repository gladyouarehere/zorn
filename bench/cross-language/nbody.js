'use strict';

const path = require('node:path');
const [upstream, steps, expected, tolerance, warmup, samples] = process.argv.slice(2);
const workload = require(path.join(upstream, 'nbody.js')).newInstance();
// Capture the energy from the upstream verification hook at arbitrary step counts.
workload.verifyResult = energy => energy;
const kernel = () => workload.innerBenchmarkLoop(Number(steps));
function check(energy) {
  if (!(Math.abs(energy - Number(expected)) <= Number(tolerance))) {
    throw new Error(`NBody energy at ${steps} steps: ${energy}, expected ${expected}`);
  }
}
const first = kernel();
check(first);
for (let i = 0; i < Number(warmup); i++) {
  check(kernel());
}
let last = first;
const times = [];
for (let i = 0; i < Number(samples); i++) {
  const start = process.hrtime.bigint();
  last = kernel();
  times.push(Number(process.hrtime.bigint() - start));
  check(last);
}
console.log(JSON.stringify({ result: first, result_final: last, ns_per_batch: times }));
