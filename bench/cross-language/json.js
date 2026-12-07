// Adapter for the unmodified AWFY JavaScript Json parser (see AWFY-LICENSE.md).
const path = require('path');
const { newInstance } = require(path.join(process.argv[2], 'json.js'));
const warmup = Number(process.argv[3]), samples = Number(process.argv[4]);
if (!Number.isInteger(warmup) || warmup < 0 || !Number.isInteger(samples) || samples < 1) {
  throw new Error('invalid iteration count');
}
const benchmark = newInstance();
let sink;
function kernel() {
  const root = benchmark.benchmark();
  if (!benchmark.verifyResult(root)) throw new Error('Json oracle mismatch');
  const head = root.asObject().get('head');
  const first = root.asObject().get('operations').asArray().get(0);
  if (head.asObject().get('requestCounter').toString() !== '4' || !first.isArray() ||
      first.asArray().size() !== 2 || first.asArray().get(0).string !== 'destroy' ||
      first.asArray().get(1).string !== 'w54') throw new Error('Json contents mismatch');
  sink = root;
  sink = null;
  return 156;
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
