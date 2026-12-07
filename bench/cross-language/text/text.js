'use strict';
const fs = require('fs');
const inspector = require('inspector');
const { TextDecoder } = require('util');
const decoder = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });
const needle = Buffer.from('needle');
const reject = () => [false, 0];

function csv(b) {
  let pos = 0, state = 0, fields = 1, sum = 0;
  while (pos < b.length) {
    const c = b[pos];
    if (state === 2) {
      if (c === 34) {
        if (pos + 1 < b.length && b[pos + 1] === 34) { sum += 34; pos++; }
        else state = 3;
      } else {
        if ((c < 32 && c !== 13 && c !== 10) || c === 127) return reject();
        sum += c;
      }
    } else if (c === 44) { fields++; state = 0; }
    else if (c === 13 && pos + 1 < b.length && b[pos + 1] === 10) {
      if (fields !== 4) return reject();
      sum += fields * 13 + 257; fields = 1; state = 0; pos++;
    } else if (c === 13 || c === 10 || state === 3) return reject();
    else if (c === 34) { if (state !== 0) return reject(); state = 2; }
    else { if (c < 32 || c === 127) return reject(); state = 1; sum += c; }
    pos++;
  }
  if (state === 2) return reject();
  if (state !== 0 || fields !== 1) { if (fields !== 4) return reject(); sum += fields * 13 + 257; }
  return [true, sum];
}
function logparse(b) {
  let pos = 0, sum = 0;
  const digit = c => c >= 48 && c <= 57;
  const starts = value => {
    if (pos + value.length > b.length) return false;
    for (let i = 0; i < value.length; i++) if (b[pos + i] !== value.charCodeAt(i)) return false;
    return true;
  };
  while (pos < b.length) {
    const start = pos;
    for (let part = 0; part < 4; part++) {
      let digits = 0, value = 0;
      while (pos < b.length && digit(b[pos])) {
        if (++digits > 3) return reject();
        value = value * 10 + b[pos++] - 48;
      }
      if (!digits || value > 255) return reject();
      if (part < 3) { if (pos === b.length || b[pos] !== 46) return reject(); pos++; }
    }
    if (!starts(' - ')) return reject();
    pos += 3;
    let begin = pos;
    while (pos < b.length && b[pos] !== 32 && b[pos] !== 13 && b[pos] !== 10) pos++;
    if (pos === begin || !starts(' [')) return reject();
    pos += 2; begin = pos;
    while (pos < b.length && b[pos] !== 91 && b[pos] !== 93 && b[pos] !== 13 && b[pos] !== 10) pos++;
    if (pos === begin || !starts('] "')) return reject();
    pos += 3; begin = pos;
    while (pos < b.length && b[pos] >= 65 && b[pos] <= 90) pos++;
    if (pos === begin || pos === b.length || b[pos] !== 32) return reject();
    pos++; begin = pos;
    while (pos < b.length && b[pos] !== 32 && b[pos] !== 13 && b[pos] !== 10) pos++;
    if (pos === begin || !starts(' HTTP/1.1" ')) return reject();
    pos += 11;
    let status = 0;
    for (let i = 0; i < 3; i++) { if (pos === b.length || !digit(b[pos])) return reject(); status = status * 10 + b[pos++] - 48; }
    if (status < 100 || status > 599 || pos === b.length || b[pos] !== 32) return reject();
    pos++; begin = pos; let count = 0;
    while (pos < b.length && digit(b[pos])) {
      if (count > 429496729) return reject();
      count = count * 10 + b[pos++] - 48;
      if (count > 4294967295) return reject();
    }
    if (pos === begin || pos === b.length || b[pos] !== 10) return reject();
    pos++;
    sum += 257 + status * 13 + count;
    for (let i = start; i < pos; i++) sum += b[i];
  }
  return [true, sum];
}
function kernel(data, op) {
  let text;
  try { text = decoder.decode(data); } catch (e) { if (e instanceof TypeError) return reject(); throw e; }
  if (op === 0) return [true, data.length];
  if (op === 1) {
    let pos = 0, sum = 0;
    while (true) { const at = data.indexOf(needle, pos); if (at < 0) break; sum += at + 257; pos = at + 6; }
    return [true, sum];
  }
  if (op === 2) {
    let pos = 0, sum = 0;
    while (pos < data.length) {
      let end = Math.min(pos + 4096, data.length);
      while (end < data.length && (data[end] & 0xc0) === 0x80) end++;
      const part = Buffer.from(data.subarray(pos, end)); sum += part.length + part[0]; pos = end;
    }
    return [true, sum];
  }
  if (op === 3) {
    let sum = 0;
    for (let i = 0; i < text.length; i++) { const cp = text.codePointAt(i); sum += cp; if (cp > 0xffff) i++; }
    return [true, sum];
  }
  if (op === 4) return csv(data);
  if (op === 5) return logparse(data);
  throw Error('operation');
}
const post = (session, method, params = {}) => new Promise((resolve, rejectPromise) => {
  session.post(method, params, (error, value) => error ? rejectPromise(error) : resolve(value));
});
function allocationCount(snapshot) {
  const infoFields = snapshot.snapshot.meta.trace_function_info_fields;
  const nodeFields = snapshot.snapshot.meta.trace_node_fields;
  const info = snapshot.trace_function_infos, strings = snapshot.strings;
  let count = 0;
  const stack = [[snapshot.trace_tree, false]];
  while (stack.length) {
    const [nodes, parent] = stack.pop();
    for (let i = 0; i < nodes.length; i += nodeFields.length) {
      const index = nodes[i + nodeFields.indexOf('function_info_index')] * infoFields.length;
      const name = strings[info[index + infoFields.indexOf('name')]];
      const source = strings[info[index + infoFields.indexOf('script_name')]];
      const inside = parent || (name === 'kernel' && source.endsWith('/text.js'));
      if (inside) count += nodes[i + nodeFields.indexOf('count')];
      stack.push([nodes[i + nodeFields.indexOf('children')], inside]);
    }
  }
  return count;
}
async function profileAllocations(data, op, expected) {
  const session = new inspector.Session(); session.connect();
  const chunks = [];
  const onChunk = message => chunks.push(message.params.chunk);
  session.on('HeapProfiler.addHeapSnapshotChunk', onChunk);
  try {
    await post(session, 'HeapProfiler.startTrackingHeapObjects', { trackAllocations: true });
    const got = kernel(data, op);
    if (got[0] !== expected[0] || got[1] !== expected[1]) throw Error('counted result differs');
    await post(session, 'HeapProfiler.takeHeapSnapshot', { reportProgress: false });
  } finally {
    session.removeListener('HeapProfiler.addHeapSnapshotChunk', onChunk);
    session.disconnect();
  }
  return allocationCount(JSON.parse(chunks.join('')));
}
async function main() {
  if (process.argv.length !== 6) throw Error('usage');
  const data = fs.readFileSync(process.argv[2]);
  const [op, warmup, samples] = process.argv.slice(3).map(Number);
  if (![op, warmup, samples].every(Number.isInteger) || op < 0 || op > 5 || warmup < 0 || samples < 1) throw Error('arguments');
  const times = [], counts = []; let expected;
  for (let i = 0; i < warmup + samples; i++) {
    const start = process.hrtime.bigint(); const got = kernel(data, op); const ns = Number(process.hrtime.bigint() - start);
    if (expected && (got[0] !== expected[0] || got[1] !== expected[1])) throw Error('unstable result');
    expected = got;
    if (i >= warmup) times.push(ns);
  }
  if (process.env.TEXT_ALLOC_PROFILE !== '0') {
    for (let i = 0; i < samples; i++) counts.push(await profileAllocations(data, op, expected));
  }
  console.log(JSON.stringify({ accepted: expected[0], checksum: expected[1], ns_per_step: times, allocation_calls: counts }));
}
main().catch(e => { console.error(e); process.exitCode = 2; });
