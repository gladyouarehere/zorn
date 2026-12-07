'use strict';
const fs = require('fs');
const [count, warmup, samples] = process.argv.slice(2).map(Number);
function makeTable() {
  const table = new Array(count);
  for (let i = 0; i < count; i++) {
    const block = new Uint8Array(4096);
    block[0] = 1; block[4095] = 2;
    table[i] = block;
  }
  return table;
}
function checksum(table) {
  let sum = 0;
  for (const block of table) sum += block[0] + block[4095];
  return sum;
}
function checkpoint(phase, table) {
  console.log(JSON.stringify({phase, checksum: checksum(table)}));
  const input = Buffer.alloc(1);
  if (fs.readSync(0, input, 0, 1, null) !== 1 || input[0] !== 10) throw new Error('checkpoint closed');
  if (checksum(table) !== 3 * count) throw new Error('checkpoint oracle');
}
const expected = 3 * count;
const retained = makeTable();
if (checksum(retained) !== expected) throw new Error('retained oracle');
checkpoint('retained', retained);
let transient = makeTable();
if (checksum(transient) !== expected) throw new Error('transient oracle');
checkpoint('transient', transient);
transient = null;
const times = [];
for (let i = 0; i < warmup + samples; i++) {
  const start = process.hrtime.bigint();
  transient = makeTable();
  if (checksum(transient) !== expected) throw new Error('cycle oracle');
  transient = null;
  const elapsed = Number(process.hrtime.bigint() - start);
  if (i >= warmup) times.push(elapsed);
}
const result = checksum(retained);
if (result !== expected) throw new Error('retained oracle');
console.log(JSON.stringify({checksum: result, cycle_ns: times}));
