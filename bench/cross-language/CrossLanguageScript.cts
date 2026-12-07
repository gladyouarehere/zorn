// Runtime-sized AWFY adapters; the upstream kernels remain in the pinned checkout.
// Derived workloads are covered by AWFY-LICENSE.md.
declare const process: any;
declare function require(name: string): any;

type Result = { value: number; checksum: number };
const path = require('node:path');
const args: string[] = process.argv.slice(2);
const [upstream, name, variant, sizeText, expectedText, warmupText, samplesText, mode,
       probeSizeText, probeExpectedText] = args;
const size = Number(sizeText), expected = Number(expectedText);
const maxWarmup = Number(warmupText), samples = Number(samplesText);
const probeSize = Number(probeSizeText), probeExpected = Number(probeExpectedText);
// Eleven Permute elements make 823,059,745 calls, the largest count that fits AWFY's int32.
const sizeLimit = name === 'queens' ? 12 : name === 'sieve' ? 32 * 1024 ** 2 : name === 'permute' ? 11 : 2800;
// The upstream Queens and Permute kernels fix their sizes.
const upstreamSize = variant !== 'upstream' ? undefined : name === 'queens' ? 8 : name === 'permute' ? 6 : undefined;
if (![7, 8, 10].includes(args.length) ||
    (mode !== undefined && mode !== '--verify-only' && mode !== '--probe') ||
    (mode === '--probe' ? args.length !== 10 || !Number.isSafeInteger(probeSize) || probeSize < 1 ||
      probeSize > sizeLimit ||
      !Number.isSafeInteger(probeExpected) || (upstreamSize !== undefined && probeSize !== upstreamSize)
      : args.length > 8) ||
    !['sieve', 'queens', 'mandelbrot', 'permute'].includes(name) || !['upstream', 'matched'].includes(variant) ||
    !Number.isSafeInteger(size) || size < 1 || size > sizeLimit ||
    !Number.isSafeInteger(expected) || !Number.isSafeInteger(maxWarmup) || maxWarmup < 1 ||
    !Number.isSafeInteger(samples) || samples < 1 || (upstreamSize !== undefined && size !== upstreamSize)) {
  throw new Error('invalid workload, size, oracle, or iteration count');
}
const workload = require(path.join(upstream, name + '.js')).newInstance();
let sink = 2166136261;

// Observe every finished board. This also makes the otherwise unused queenRows
// stores in the upstream implementation contribute to the output checksum.
function boardChecksum(board: number[], n: number): number {
  let checksum = 0, columns = 0, maxs = 0, mins = 0;
  for (let row = 0; row < n; row++) {
    const col = board[row];
    if (!Number.isInteger(col) || col < 0 || col >= n) throw new Error('invalid queen board');
    const column = 1 << col, max = 1 << (row + col), min = 1 << (row + n - 1 - col);
    if ((columns & column) || (maxs & max) || (mins & min)) throw new Error('invalid queen board');
    columns |= column;
    maxs |= max;
    mins |= min;
    checksum += (row + 1) * (col + 1);
  }
  return checksum;
}

class Board {
  rows: boolean[];
  maxs: boolean[];
  mins: boolean[];
  queens: number[];
  constructor(publicSize: number) {
    this.rows = new Array(publicSize).fill(true);
    this.maxs = new Array(publicSize * 2).fill(true);
    this.mins = new Array(publicSize * 2).fill(true);
    this.queens = new Array(publicSize).fill(-1);
  }
  place(column: number): boolean {
    const n = this.rows.length;
    for (let row = 0; row < n; row++) {
      const max = column + row, min = column + n - 1 - row;
      if (this.rows[row] && this.maxs[max] && this.mins[min]) {
        this.queens[row] = column;
        this.rows[row] = this.maxs[max] = this.mins[min] = false;
        if (column === n - 1 || this.place(column + 1)) return true;
        this.rows[row] = this.maxs[max] = this.mins[min] = true;
      }
    }
    return false;
  }
}

class Permuter {
  count: number;
  v: number[];
  constructor(n: number) {
    this.count = 0;
    // Distinct elements make every swap move data; AWFY's zero-filled array cannot show one.
    this.v = new Array(n).fill(0);
    for (let i = 0; i < n; i++) this.v[i] = i;
  }
  permute(n: number): void {
    this.count += 1;
    if (n !== 0) {
      const n1 = n - 1;
      this.permute(n1);
      for (let i = n1; i >= 0; i -= 1) {
        this.swap(n1, i);
        this.permute(n1);
        this.swap(n1, i);
      }
    }
  }
  swap(i: number, j: number): void {
    const tmp = this.v[i];
    this.v[i] = this.v[j];
    this.v[j] = tmp;
  }
}

// Observe the final array as a position-weighted sum of its elements.
function arrayChecksum(values: number[]): number {
  let checksum = 0;
  for (let i = 0; i < values.length; i++) checksum += (i + 1) * values[i];
  return checksum;
}

function matchedSieve(n: number): number {
  const flags: boolean[] = new Array(n).fill(true);
  let count = 0;
  for (let i = 2; i <= n; i++) {
    if (flags[i - 1]) {
      count++;
      for (let k = i + i; k <= n; k += i) flags[k - 1] = false;
    }
  }
  return count;
}

function matchedMandelbrot(n: number): number {
  let sum = 0, byteAcc = 0, bitNum = 0;
  for (let y = 0; y < n; y++) {
    const ci = 2.0 * y / n - 1.0;
    for (let x = 0; x < n; x++) {
      let zrzr = 0.0, zi = 0.0, zizi = 0.0, escape = 0;
      const cr = 2.0 * x / n - 1.5;
      for (let z = 0; z < 50; z++) {
        const zr = zrzr - zizi + cr;
        zi = 2.0 * zr * zi + ci;
        zrzr = zr * zr;
        zizi = zi * zi;
        if (zrzr + zizi > 4.0) { escape = 1; break; }
      }
      byteAcc = (byteAcc << 1) + escape;
      bitNum++;
      if (bitNum === 8 || x === n - 1) {
        if (bitNum !== 8) byteAcc <<= 8 - bitNum;
        sum += byteAcc;
        byteAcc = bitNum = 0;
      }
    }
  }
  return sum;
}

let upstreamBoardSum = 0;
if (name === 'queens' && variant === 'upstream') {
  const originalQueens = workload.queens.bind(workload);
  workload.queens = () => {
    const solved: boolean = originalQueens();
    if (solved) upstreamBoardSum += boardChecksum(workload.queenRows, size);
    return solved;
  };
}

function kernel(n: number): Result {
  if (name === 'sieve') {
    // The upstream sieve method accepts the same runtime input as the matched port.
    const value: number = variant === 'upstream'
      ? workload.sieve(new Array(n).fill(true), n) : matchedSieve(n);
    return { value, checksum: value };
  }
  if (name === 'mandelbrot') {
    const value: number = variant === 'upstream' ? workload.mandelbrot(n) : matchedMandelbrot(n);
    return { value, checksum: value };
  }
  if (name === 'permute') {
    // Every swap is undone after its recursive call, so the array must be restored.
    if (variant === 'upstream') {
      const value = Number(workload.benchmark());
      const values: number[] = workload.v;
      if (!Array.isArray(values) || values.length !== n || values.some((element) => element !== 0)) {
        throw new Error('permutation array was not restored');
      }
      return { value, checksum: arrayChecksum(values) };
    }
    const permuter = new Permuter(n);
    permuter.permute(n);
    const restored = permuter.v.every((element, i) => element === i);
    return { value: restored ? permuter.count : 0, checksum: arrayChecksum(permuter.v) };
  }
  if (variant === 'upstream') {
    upstreamBoardSum = 0;
    const value = Number(workload.benchmark());
    return { value, checksum: upstreamBoardSum };
  }
  let checksum = 0;
  for (let i = 0; i < 10; i++) {
    const board = new Board(n);
    if (!board.place(0)) return { value: 0, checksum };
    checksum += boardChecksum(board.queens, n);
  }
  return { value: 1, checksum };
}

function check(result: Result, oracle = expected, input = size): void {
  if (result.value !== oracle) throw new Error(`oracle mismatch: expected ${oracle}, got ${result.value}`);
  sink = (Math.imul(sink ^ result.checksum, 16777619) ^ input) >>> 0;
}
function timed(): number {
  const start = process.hrtime.bigint();
  const result = kernel(size);
  const elapsed = Number(process.hrtime.bigint() - start);
  check(result);
  return elapsed;
}
function stable(times: number[]): boolean {
  if (times.length < 150 || times.length % 50 !== 0) return false;
  const medians: number[] = [];
  for (let i = times.length - 150; i < times.length; i += 50) {
    const window = times.slice(i, i + 50).sort((a, b) => a - b);
    medians.push((window[24] + window[25]) / 2);
  }
  return Math.max(...medians) <= Math.min(...medians) * 1.10;
}

if (mode === '--verify-only') {
  const result = kernel(size);
  check(result);
  process.stdout.write(JSON.stringify({ result: result.value, sink }) + '\n');
} else {
  const first = timed();
  process.stdout.write(JSON.stringify({ result: expected, first_ns: first }) + '\n');
  const warmup = [first];
  let reached = false;
  while (warmup.length < maxWarmup && !reached) {
    warmup.push(timed());
    reached = stable(warmup);
  }
  // The preceding preflight is a separate process, preserving this process's
  // cold first call. Check again immediately before the warm timed batch.
  check(kernel(size));
  const steady: number[] = [];
  for (let i = 0; i < samples; i++) steady.push(timed());
  const last = kernel(size);
  check(last);
  let probe = null;
  if (mode === '--probe') {
    const result = kernel(probeSize);
    const previousSink = sink;
    check(result, probeExpected, probeSize);
    probe = { size: probeSize, result: result.value, checksum: result.checksum, previous_sink: previousSink, sink };
  }
  process.stdout.write(JSON.stringify({ result_final: last.value, warmup_ns: warmup,
    warmup_stable: reached, steady_ns: steady, sink, probe,
    versions: process.versions, input_arguments: process.execArgv,
    node_options: process.env.NODE_OPTIONS || null }) + '\n');
}
