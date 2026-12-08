// Columnar query benchmark: Node.js port. See README.md for the contract.
// usage: node columnar.js ROWS MODE WARMUP ITERATIONS   (MODE 0 filter, 1 aggregate, 2 join)
// u32 products use Math.imul and `>>> 0`; totals and 64-bit group sums are Numbers,
// exact because they stay below 2^53.
'use strict';

const GROUPS = 65536;
const KEY_MULTIPLIER = 0x2545F491;
const HASH_MULTIPLIER = 0x9E3779B1;
const FNV_BASIS = 2166136261;
const FNV_PRIME = 16777619;
const TWO_32 = 4294967296;
const USAGE = 'usage: columnar ROWS MODE WARMUP ITERATIONS';

function fail(what) {
  process.stderr.write(`columnar: ${what}\n`);
  process.exit(2);
}

/** Growable typed vector: starts empty, doubles from 16 entries. */
class Vec {
  constructor(Type = Uint32Array) {
    this.Type = Type;
    this.data = new Type(0);
    this.len = 0;
  }

  push(x) {
    if (this.len === this.data.length) {
      const data = new this.Type(this.len ? this.len * 2 : 16);
      data.set(this.data);
      this.data = data;
    }
    this.data[this.len++] = x;
  }
}

const fold = (h, v) => Math.imul(h ^ v, FNV_PRIME) >>> 0;

function bitsFor(cap) {
  let bits = 0;
  while (2 ** bits < cap) bits++;
  return bits;
}

function capacity(entries) {
  let cap = 1;
  while (cap < 2 * entries) cap *= 2;
  return cap;
}

const slotOf = (key, bits) => (bits ? Math.imul(key, HASH_MULTIPLIER) >>> (32 - bits) : 0);

function generate(n) {
  const m = Math.max(1, Math.floor(n / 8));
  const t = {
    n, m,
    cust: new Uint32Array(n), grp: new Uint32Array(n), quantity: new Uint32Array(n),
    price: new Uint32Array(n), discount: new Uint32Array(n), date: new Uint32Array(n),
    dkey: new Uint32Array(m), region: new Uint32Array(m),
  };
  let x = 2463534242 | 0;
  const next = () => {
    x ^= x << 13;
    x ^= x >>> 17;
    x ^= x << 5;
    return x >>> 0;
  };
  const domain = m + Math.floor(m / 4);
  for (let j = 0; j < m; j++) {
    t.dkey[j] = Math.imul(j, KEY_MULTIPLIER) & 0x7FFFFFFF;
    t.region[j] = next() % 25;
  }
  for (let i = 0; i < n; i++) {
    t.cust[i] = Math.imul(next() % domain, KEY_MULTIPLIER) & 0x7FFFFFFF;
    t.grp[i] = (next() % GROUPS) * 7919 + 1;
    t.quantity[i] = next() % 50 + 1;
    t.price[i] = next() % 100000 + 100;
    t.discount[i] = next() % 11;
    t.date[i] = next() % 2557;
  }
  return t;
}

function filter(t) {
  const { n, date, discount, quantity, price } = t;
  const sel = new Vec();
  for (let i = 0; i < n; i++) {
    if (date[i] >= 365 && date[i] < 1460 && discount[i] >= 2 && discount[i] <= 8 && quantity[i] < 30) sel.push(i);
  }
  let total = 0;
  let digest = 0;
  for (let k = 0; k < sel.len; k++) {
    const i = sel.data[k];
    const rev = price[i] * (100 - discount[i]);
    total += rev;
    digest = (digest + fold(fold(FNV_BASIS, i), rev)) >>> 0;
  }
  return [sel.len, total, digest];
}

function aggregate(t) {
  const { n, grp, quantity, price, discount } = t;
  const cap = capacity(Math.min(n, GROUPS));
  const bits = bitsFor(cap);
  const mask = cap - 1;
  const slots = new Uint32Array(cap);
  const key = new Vec(), count = new Vec(), qty = new Vec(), low = new Vec(), high = new Vec();
  const sum = new Vec(Float64Array);
  for (let i = 0; i < n; i++) {
    const k = grp[i];
    let s = slotOf(k, bits);
    let g;
    while ((g = slots[s]) && key.data[g - 1] !== k) s = (s + 1) & mask;
    const p = price[i];
    const rev = p * (100 - discount[i]);
    if (!g) {
      slots[s] = key.len + 1;
      key.push(k);
      count.push(1);
      qty.push(quantity[i]);
      low.push(p);
      high.push(p);
      sum.push(rev);
    } else {
      g--;
      count.data[g]++;
      qty.data[g] += quantity[i];
      sum.data[g] += rev;
      if (p < low.data[g]) low.data[g] = p;
      if (p > high.data[g]) high.data[g] = p;
    }
  }
  let total = 0;
  let digest = 0;
  for (let g = 0; g < key.len; g++) {
    const s = sum.data[g];
    let h = fold(fold(fold(FNV_BASIS, key.data[g]), count.data[g]), qty.data[g]);
    h = fold(fold(h, s % TWO_32), Math.floor(s / TWO_32));
    digest = (digest + fold(fold(h, low.data[g]), high.data[g])) >>> 0;
    total += s;
  }
  return [key.len, total, digest];
}

function join(t) {
  const { n, m, cust, dkey, region, price, discount } = t;
  const cap = capacity(m);
  const bits = bitsFor(cap);
  const mask = cap - 1;
  const slots = new Uint32Array(cap);
  for (let j = 0; j < m; j++) {
    let s = slotOf(dkey[j], bits);
    while (slots[s]) s = (s + 1) & mask;
    slots[s] = j + 1;
  }
  const left = new Vec(), right = new Vec();
  for (let i = 0; i < n; i++) {
    const k = cust[i];
    let s = slotOf(k, bits);
    let e;
    while ((e = slots[s])) {
      if (dkey[e - 1] === k) {
        left.push(i);
        right.push(e - 1);
        break;
      }
      s = (s + 1) & mask;
    }
  }
  let total = 0;
  let digest = 0;
  for (let k = 0; k < left.len; k++) {
    const i = left.data[k], j = right.data[k], r = region[j];
    total += price[i] * (100 - discount[i]) * (r + 1);
    digest = (digest + fold(fold(fold(FNV_BASIS, i), j), r)) >>> 0;
  }
  return [left.len, total, digest];
}

function arg(s, max) {
  if (!/^[0-9]+$/.test(s) || Number(s) > max) fail(USAGE);
  return Number(s);
}

function main() {
  const argv = process.argv.slice(2);
  if (argv.length !== 4) fail(USAGE);
  const n = arg(argv[0], 2 ** 24), mode = arg(argv[1], 2);
  const warmup = arg(argv[2], 1000), iterations = arg(argv[3], 1000);
  if (!n) fail('ROWS must be positive');
  const run = [filter, aggregate, join][mode];
  let start = process.hrtime.bigint();
  const t = generate(n);
  const generateNs = process.hrtime.bigint() - start;
  const elapsed = [], counts = [], totals = [], digests = [];
  for (let k = 0; k < warmup; k++) run(t);
  for (let k = 0; k < iterations; k++) {
    start = process.hrtime.bigint();
    const [count, total, digest] = run(t);
    elapsed.push(process.hrtime.bigint() - start);
    counts.push(count);
    totals.push(total);
    digests.push(digest);
  }
  const list = (values) => `[${values.map((v) => BigInt(v).toString()).join(',')}]`;
  process.stdout.write(`{"rows":${n},"mode":"${['filter', 'aggregate', 'join'][mode]}","generate_ns":${generateNs}`
    + `,"elapsed_ns":${list(elapsed)},"counts":${list(counts)},"totals":${list(totals)},"digests":${list(digests)}}\n`);
}

main();
