// Drives the unmodified upstream AWFY JavaScript Havlak benchmark (havlak.js,
// Copyright 2011 Google Inc., Apache-2.0; see AWFY-LICENSE.md).
//
// Timed mode:   node havlak.js UPSTREAM_JS_DIR INNER WARMUP SAMPLES
// Profile mode: node havlak.js --profile UPSTREAM_JS_DIR INNER WARMUP SAMPLES
// The upstream file is compiled in place, with one appended export line, so
// its relative requires resolve to the upstream benchmark.js and som.js.
'use strict';
const fs = require('fs');
const inspector = require('inspector');
const Module = require('module');
const path = require('path');
const { pathToFileURL } = require('url');
const v8 = require('v8');

const EXPECTED_NODES = 5213;
// Upstream Havlak.verifyResult, kept here because the upstream version writes
// to stdout for an unknown INNER value.
const EXPECTED_LOOPS = new Map([[15000, 46602], [1500, 6102], [150, 2052], [15, 1647], [1, 1605]]);

function usage(message) {
  const error = new Error(message);
  error.usage = true;
  return error;
}

function parseCount(text) {
  if (!/^[0-9]+$/.test(text)) throw usage(`not a decimal integer: ${text}`);
  const value = Number(text);
  if (!Number.isSafeInteger(value) || value > 2147483647) throw usage(`argument too large: ${text}`);
  return value;
}

function loadLoopTesterApp(dir) {
  const file = path.resolve(dir, 'havlak.js');
  const source = fs.readFileSync(file, 'utf8');
  const marker = 'exports.newInstance = () => new Havlak();';
  if (source.split(marker).length !== 2) throw new Error(`${file}: expected exactly one '${marker}'`);
  const upstream = new Module(file, module);
  upstream.filename = file;
  upstream.paths = Module._nodeModulePaths(path.dirname(file));
  upstream._compile(`${source}\nexports.LoopTesterApp = LoopTesterApp;\n`, file);
  const { LoopTesterApp } = upstream.exports;
  if (typeof LoopTesterApp !== 'function') throw new Error(`${file}: LoopTesterApp not found`);
  return LoopTesterApp;
}

function packChecked(result, inner) {
  if (!Array.isArray(result) || result.length !== 2 || result[0] !== EXPECTED_LOOPS.get(inner) ||
      result[1] !== EXPECTED_NODES) {
    throw new Error(`Havlak oracle mismatch: ${JSON.stringify(result)}`);
  }
  return result[0] * 4294967296 + result[1];
}

function allocatedBytes() {
  const value = v8.getHeapStatistics().total_allocated_bytes;
  if (!Number.isSafeInteger(value) || value <= 0) {
    throw new Error('v8.getHeapStatistics().total_allocated_bytes is missing');
  }
  return value;
}

// total_allocated_bytes must count JS heap allocations: N arrays of 64 holes
// take at least 64 tagged slots each (4 bytes with pointer compression).
function checkAllocatedBytesCounter() {
  const n = 20000, keep = new Array(n);
  const before = allocatedBytes();
  for (let i = 0; i < n; i++) keep[i] = new Array(64);
  const perObject = (allocatedBytes() - before) / n;
  if (!(perObject >= 256 && perObject < 4096) || keep.length !== n) {
    throw new Error(`total_allocated_bytes grew by ${perObject} bytes per 64-slot array`);
  }
}

let LoopTesterApp;

// The profile mode attributes allocations to this function's subtree.
function invocation(inner) {
  return new LoopTesterApp().main(inner, 50, 10, 10, 5);
}

function timed(inner, warmup, samples) {
  checkAllocatedBytesCounter();
  const times = [], allocations = [];
  let first, last;
  for (let i = 0; i < warmup + samples; i++) {
    const before = allocatedBytes();
    const start = process.hrtime.bigint();
    const result = invocation(inner);
    const ns = Number(process.hrtime.bigint() - start);
    const after = allocatedBytes();
    last = packChecked(result, inner);
    if (i === 0) first = last;
    if (i >= warmup) {
      times.push(ns);
      allocations.push({ v8_allocated_bytes: after - before });
    }
  }
  return { result: first, result_final: last, ns_per_step: times, allocations };
}

const post = (session, method, params = {}) => new Promise((resolve, reject) => {
  session.post(method, params, (error, value) => error ? reject(error) : resolve(value));
});

// Sums count and size over the trace-tree subtree of this script's invocation().
function invocationAllocations(snapshot) {
  const infoFields = snapshot.snapshot.meta.trace_function_info_fields;
  const nodeFields = snapshot.snapshot.meta.trace_node_fields;
  const infos = snapshot.trace_function_infos, strings = snapshot.strings;
  const field = name => {
    const at = nodeFields.indexOf(name);
    if (at < 0) throw new Error(`trace node field ${name} missing`);
    return at;
  };
  const fnIndex = field('function_info_index'), countIndex = field('count');
  const sizeIndex = field('size'), childrenIndex = field('children');
  const nameIndex = infoFields.indexOf('name'), scriptIndex = infoFields.indexOf('script_name');
  const scripts = new Set([__filename, pathToFileURL(__filename).href]);
  let objects = 0, bytes = 0, roots = 0;
  const stack = [[snapshot.trace_tree, false]];
  while (stack.length) {
    const [nodes, parentInside] = stack.pop();
    for (let i = 0; i < nodes.length; i += nodeFields.length) {
      const info = nodes[i + fnIndex] * infoFields.length;
      let inside = parentInside;
      if (!inside && strings[infos[info + nameIndex]] === 'invocation' &&
          scripts.has(strings[infos[info + scriptIndex]])) {
        inside = true;
        roots++;
      }
      if (inside) {
        objects += nodes[i + countIndex];
        bytes += nodes[i + sizeIndex];
      }
      stack.push([nodes[i + childrenIndex], inside]);
    }
  }
  if (roots === 0) throw new Error('invocation() not found in the allocation trace tree');
  return { objects, bytes };
}

async function profiledInvocation(inner) {
  const session = new inspector.Session();
  session.connect();
  const chunks = [];
  const onChunk = message => chunks.push(message.params.chunk);
  session.on('HeapProfiler.addHeapSnapshotChunk', onChunk);
  let result;
  try {
    await post(session, 'HeapProfiler.startTrackingHeapObjects', { trackAllocations: true });
    result = invocation(inner);
    await post(session, 'HeapProfiler.takeHeapSnapshot', { reportProgress: false });
    // stopTrackingHeapObjects streams a second snapshot; keep only the first.
    session.removeListener('HeapProfiler.addHeapSnapshotChunk', onChunk);
    await post(session, 'HeapProfiler.stopTrackingHeapObjects', { reportProgress: false });
  } finally {
    session.removeListener('HeapProfiler.addHeapSnapshotChunk', onChunk);
    session.disconnect();
  }
  return { result, ...invocationAllocations(JSON.parse(chunks.join(''))) };
}

// The trace tree records one node count per heap allocation. Optimized code
// folds several objects into one allocation, so with folding on the count
// depends on when TurboFan and Maglev tier up and varies between samples.
// Escape analysis stays on, so eliminated objects are not counted.
const PROFILE_V8_FLAGS = ['--no-turbo-allocation-folding', '--maglev-allocation-folding=0'];

async function profile(inner, warmup, samples) {
  const objects = [], bytes = [];
  let first, last;
  for (let i = 0; i < warmup; i++) {
    last = packChecked(invocation(inner), inner);
    if (i === 0) first = last;
  }
  for (let i = 0; i < samples; i++) {
    const started = process.hrtime.bigint();
    const counted = await profiledInvocation(inner);
    last = packChecked(counted.result, inner);
    if (warmup === 0 && i === 0) first = last;
    if (!(counted.objects > 0)) throw new Error('no allocations recorded under invocation()');
    objects.push(counted.objects);
    bytes.push(counted.bytes);
    const ms = Number((process.hrtime.bigint() - started) / 1000000n);
    process.stderr.write(`havlak-js profile sample ${i}: objects ${counted.objects}, bytes ${counted.bytes}, ms ${ms}\n`);
  }
  return { result: first, result_final: last, allocation_objects: objects, allocation_bytes: bytes };
}

async function main() {
  const args = process.argv.slice(2);
  const profiled = args[0] === '--profile';
  if (profiled) args.shift();
  if (args.length !== 4) throw usage('usage: havlak.js [--profile] UPSTREAM_JS_DIR INNER WARMUP SAMPLES');
  const [inner, warmup, samples] = args.slice(1).map(parseCount);
  if (samples < 1) throw usage('SAMPLES must be at least 1');
  if (!EXPECTED_LOOPS.has(inner)) throw usage(`no oracle result for INNER ${inner}`);
  if (profiled) for (const flag of PROFILE_V8_FLAGS) v8.setFlagsFromString(flag);
  LoopTesterApp = loadLoopTesterApp(args[0]);
  const output = profiled ? await profile(inner, warmup, samples) : timed(inner, warmup, samples);
  process.stdout.write(`${JSON.stringify(output)}\n`);
}

main().catch(error => {
  process.stderr.write(`havlak.js: ${error.usage ? error.message : (error.stack || error)}\n`);
  process.exitCode = 1;
});
