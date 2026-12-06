// Times the unmodified Are We Fast Yet? Storage tree builder.
const path = require('path');
const upstream = process.argv[2];
const warmup = Number(process.argv[3]);
const samples = Number(process.argv[4]);
const { newInstance } = require(path.join(upstream, 'storage.js'));
const { Random } = require(path.join(upstream, 'som.js'));
let sink;

function kernel() {
  const storage = newInstance();
  const random = new Random();
  const tree = storage.buildTreeDepth(7, random);
  sink = tree;
  if (storage.count !== 5461 || random.seed !== 37891 || sink.length !== 4) {
    throw new Error('Storage oracle mismatch');
  }
  sink = null;
  return storage.count;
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
