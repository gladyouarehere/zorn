// Times the unmodified Are We Fast Yet? Towers implementation.
const path = require('path');
const upstream = process.argv[2];
const warmup = Number(process.argv[3]);
const samples = Number(process.argv[4]);
const { newInstance } = require(path.join(upstream, 'towers.js'));
const towers = newInstance();

function kernel() {
  const moves = towers.benchmark();
  if (moves !== 8191) throw new Error('Towers oracle mismatch');
  return moves;
}

if (!Number.isInteger(warmup) || warmup < 0 || !Number.isInteger(samples) || samples < 1) {
  throw new Error('invalid iteration count');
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
console.log(JSON.stringify({ result: first, result_final: last, ns_per_step: times }));
