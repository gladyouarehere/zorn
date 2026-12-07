// Time the pinned upstream Are We Fast Yet? List implementation.
const path = require('path');
const { newInstance } = require(path.join(process.argv[2], 'list.js'));
const list = newInstance();
function kernel() {
  const result = list.benchmark();
  if (result !== 10) throw new Error('List oracle mismatch');
  return result;
}
if (process.argv[3] === '--memory') {
  let peak = 0, depth = 0;
  const original = list.makeList;
  list.makeList = function(n) {
    depth++;
    const result = original.call(this, n);
    depth--;
    if (depth === 0) peak = Math.max(peak, process.memoryUsage().heapUsed);
    return result;
  };
  global.gc();
  const baseline = process.memoryUsage().heapUsed;
  peak = baseline;
  const result = kernel();
  peak = Math.max(peak, process.memoryUsage().heapUsed);
  console.log(JSON.stringify({ result, baseline_heap_bytes: baseline, peak_heap_bytes: peak }));
} else {
  const warmup = Number(process.argv[3]), samples = Number(process.argv[4]);
  if (!Number.isInteger(warmup) || warmup < 0 || !Number.isInteger(samples) || samples < 1)
    throw new Error('invalid iteration count');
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
}
