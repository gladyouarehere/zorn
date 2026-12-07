// Time the unmodified AWFY CD collision detector for the requested number of aircraft.
const path = require('path');
const warmup = Number(process.argv[3]), samples = Number(process.argv[4]);
const aircraft = Number(process.argv[5]);
if (!Number.isInteger(warmup) || warmup < 0 || !Number.isInteger(samples) || samples < 1 ||
    !Number.isInteger(aircraft) || aircraft < 1)
  throw new Error('invalid iteration count or size');
const cd = require(path.resolve(process.argv[2])).newInstance();
// The body of upstream's innerBenchmarkLoop, keeping the count that it verifies.
function kernel() {
  const collisions = cd.cd(aircraft);
  if (!cd.verifyResult(collisions, aircraft)) throw new Error(`CD oracle mismatch: ${collisions}`);
  return collisions;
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
