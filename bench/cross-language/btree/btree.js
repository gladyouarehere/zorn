'use strict';
/* Node.js port of the B+ tree key-value and WAL benchmark (see README.md).
 *
 *   node btree.js memory N ROUNDS
 *   node btree.js wal N ROUNDS DIR GROUP
 *
 * A line-by-line port of btree.c: the same node layout, split, borrow and
 * merge rules give the same tree shape. Keys and values stay below 2^32, so
 * plain numbers are exact. Nodes come from `new Node` and dropped nodes are
 * reclaimed by the garbage collector. */
const fs = require('fs');

const MAX_KEYS = 63;
const MIN_KEYS = 31;
const SCAN_LEN = 100;
const PAGE = 4096;
const RECORD = 32;
const TORN = 20;
const WAL_MAGIC = 0x57414c31;
const OP_PUT = 1;
const OP_DEL = 2;
const FNV_INIT = 2166136261;
const TWO32 = 4294967296;

let out = '';

function die(what) {
  fs.writeSync(2, 'btree: ' + what + '\n');
  /* exit() in C flushes what stdio has buffered so far. */
  if (out.length) fs.writeSync(1, out);
  process.exit(1);
}

function nowNs() {
  return process.hrtime.bigint();
}

const KEY_MUL = 2654435761 | 0;
function keyOf(i) { return Math.imul(i, KEY_MUL) >>> 0; }
function valOf(k) { return (k ^ 0x5bd1e995) >>> 0; }
function fnv(h, x) { return Math.imul(h ^ x, 16777619) >>> 0; }

class Node {
  constructor(leaf) {
    this.leaf = leaf;
    this.n = 0;
    this.keys = new Float64Array(MAX_KEYS);
    this.vals = new Float64Array(MAX_KEYS);
    this.kids = new Array(MAX_KEYS + 1).fill(null);
    this.next = null;
  }
}

class Tree {
  constructor() { this.root = new Node(true); }
}

function treeFree(t) { t.root = null; }

/* First index i with k < keys[i], or n. */
function childIndex(n, k) {
  let i = 0;
  while (i < n.n && k >= n.keys[i]) i++;
  return i;
}

/* First index i with keys[i] >= k, or n. */
function lowerBound(n, k) {
  let i = 0;
  while (i < n.n && n.keys[i] < k) i++;
  return i;
}

function splitChild(parent, i) {
  const c = parent.kids[i];
  const r = new Node(c.leaf);
  let sep;
  if (c.leaf) {
    /* left keeps 32, right takes 31; the separator is copied up */
    for (let j = 0; j < MAX_KEYS - 32; j++) {
      r.keys[j] = c.keys[32 + j];
      r.vals[j] = c.vals[32 + j];
    }
    r.n = MAX_KEYS - 32;
    c.n = 32;
    r.next = c.next;
    c.next = r;
    sep = r.keys[0];
  } else {
    /* left keeps 31 keys, key 31 moves up, right takes 31 */
    for (let j = 0; j < MAX_KEYS - 32; j++) r.keys[j] = c.keys[32 + j];
    for (let j = 0; j <= MAX_KEYS - 32; j++) r.kids[j] = c.kids[32 + j];
    r.n = MAX_KEYS - 32;
    sep = c.keys[31];
    c.n = 31;
  }
  for (let j = parent.n; j > i; j--) {
    parent.keys[j] = parent.keys[j - 1];
    parent.kids[j + 1] = parent.kids[j];
  }
  parent.keys[i] = sep;
  parent.kids[i + 1] = r;
  parent.n++;
}

/* Inserts or replaces; returns true when the key was new. */
function treePut(t, k, v) {
  if (t.root.n === MAX_KEYS) {
    const r = new Node(false);
    r.kids[0] = t.root;
    t.root = r;
    splitChild(r, 0);
  }
  let n = t.root;
  for (;;) {
    if (n.leaf) {
      const pos = lowerBound(n, k);
      if (pos < n.n && n.keys[pos] === k) {
        n.vals[pos] = v;
        return false;
      }
      for (let j = n.n; j > pos; j--) {
        n.keys[j] = n.keys[j - 1];
        n.vals[j] = n.vals[j - 1];
      }
      n.keys[pos] = k;
      n.vals[pos] = v;
      n.n++;
      return true;
    }
    let i = childIndex(n, k);
    if (n.kids[i].n === MAX_KEYS) {
      splitChild(n, i);
      if (k >= n.keys[i]) i++;
    }
    n = n.kids[i];
  }
}

/* Returns the value, or -1 when the key is absent. */
function treeGet(t, k) {
  let n = t.root;
  while (!n.leaf) n = n.kids[childIndex(n, k)];
  const pos = lowerBound(n, k);
  if (pos < n.n && n.keys[pos] === k) return n.vals[pos];
  return -1;
}

function borrowLeft(parent, i) {
  const l = parent.kids[i - 1], c = parent.kids[i];
  for (let j = c.n; j > 0; j--) c.keys[j] = c.keys[j - 1];
  if (c.leaf) {
    for (let j = c.n; j > 0; j--) c.vals[j] = c.vals[j - 1];
    c.keys[0] = l.keys[l.n - 1];
    c.vals[0] = l.vals[l.n - 1];
    parent.keys[i - 1] = c.keys[0];
  } else {
    for (let j = c.n + 1; j > 0; j--) c.kids[j] = c.kids[j - 1];
    c.keys[0] = parent.keys[i - 1];
    c.kids[0] = l.kids[l.n];
    parent.keys[i - 1] = l.keys[l.n - 1];
  }
  l.n--;
  c.n++;
}

function borrowRight(parent, i) {
  const c = parent.kids[i], r = parent.kids[i + 1];
  if (c.leaf) {
    c.keys[c.n] = r.keys[0];
    c.vals[c.n] = r.vals[0];
    for (let j = 0; j < r.n - 1; j++) {
      r.keys[j] = r.keys[j + 1];
      r.vals[j] = r.vals[j + 1];
    }
    parent.keys[i] = r.keys[0];
  } else {
    c.keys[c.n] = parent.keys[i];
    c.kids[c.n + 1] = r.kids[0];
    parent.keys[i] = r.keys[0];
    for (let j = 0; j < r.n - 1; j++) r.keys[j] = r.keys[j + 1];
    for (let j = 0; j < r.n; j++) r.kids[j] = r.kids[j + 1];
  }
  c.n++;
  r.n--;
}

/* Merges kids[i + 1] into kids[i] and drops it. */
function merge(parent, i) {
  const l = parent.kids[i], r = parent.kids[i + 1];
  if (l.leaf) {
    for (let j = 0; j < r.n; j++) {
      l.keys[l.n + j] = r.keys[j];
      l.vals[l.n + j] = r.vals[j];
    }
    l.n += r.n;
    l.next = r.next;
  } else {
    l.keys[l.n] = parent.keys[i];
    for (let j = 0; j < r.n; j++) l.keys[l.n + 1 + j] = r.keys[j];
    for (let j = 0; j <= r.n; j++) l.kids[l.n + 1 + j] = r.kids[j];
    l.n += 1 + r.n;
  }
  for (let j = i; j < parent.n - 1; j++) {
    parent.keys[j] = parent.keys[j + 1];
    parent.kids[j + 1] = parent.kids[j + 2];
  }
  parent.n--;
}

/* Gives kids[i] (which has MIN_KEYS) one more key; returns the index of the
 * child that now covers the range kids[i] covered. */
function fill(parent, i) {
  if (i > 0 && parent.kids[i - 1].n > MIN_KEYS) {
    borrowLeft(parent, i);
    return i;
  }
  if (i < parent.n && parent.kids[i + 1].n > MIN_KEYS) {
    borrowRight(parent, i);
    return i;
  }
  if (i < parent.n) {
    merge(parent, i);
    return i;
  }
  merge(parent, i - 1);
  return i - 1;
}

/* Removes a key; returns true when it was present. */
function treeDel(t, k) {
  let n = t.root;
  let found = false;
  for (;;) {
    if (n.leaf) {
      const pos = lowerBound(n, k);
      if (pos < n.n && n.keys[pos] === k) {
        for (let j = pos; j < n.n - 1; j++) {
          n.keys[j] = n.keys[j + 1];
          n.vals[j] = n.vals[j + 1];
        }
        n.n--;
        found = true;
      }
      break;
    }
    let i = childIndex(n, k);
    if (n.kids[i].n === MIN_KEYS) i = fill(n, i);
    n = n.kids[i];
  }
  if (!t.root.leaf && t.root.n === 0) {
    const old = t.root;
    t.root = old.kids[0];
  }
  return found;
}

/* Folds up to `limit` entries with key >= start into h.fnv; returns the count. */
function treeScan(t, start, limit, h) {
  let n = t.root;
  while (!n.leaf) n = n.kids[childIndex(n, start)];
  let pos = lowerBound(n, start);
  let seen = 0;
  let f = h.fnv;
  while (n !== null && seen < limit) {
    if (pos === n.n) {
      n = n.next;
      pos = 0;
      continue;
    }
    f = fnv(fnv(f, n.keys[pos]), n.vals[pos]);
    pos++;
    seen++;
  }
  h.fnv = f;
  return seen;
}

class Shape {
  constructor() {
    this.height = 0;
    this.nodes = 0;
    this.leaves = 0;
    this.count = 0;
    this.fnv = FNV_INIT;
  }
}

function shapeWalk(n, depth, s) {
  s.nodes++;
  if (n.leaf) {
    s.leaves++;
    if (depth > s.height) s.height = depth;
    return;
  }
  for (let i = 0; i <= n.n; i++) shapeWalk(n.kids[i], depth + 1, s);
}

/* Height, node and leaf counts, and the full-scan digest. */
function treeShape(t) {
  const s = new Shape();
  shapeWalk(t.root, 1, s);
  let n = t.root;
  while (!n.leaf) n = n.kids[0];
  for (; n !== null; n = n.next)
    for (let i = 0; i < n.n; i++) {
      s.fnv = fnv(fnv(s.fnv, n.keys[i]), n.vals[i]);
      s.count++;
    }
  return s;
}

/* ---- output ------------------------------------------------------------- */

function printShape(name, s) {
  out += '"' + name + '":{"height":' + s.height + ',"nodes":' + s.nodes + ',"leaves":' + s.leaves +
    ',"count":' + s.count + ',"fnv":' + s.fnv + '}';
}

/* Nearest-rank percentiles of n > 0 samples; sorts them. */
function printLatency(name, v, n) {
  const a = v.subarray(0, n);
  a.sort();
  out += '"' + name + '":{"p50":' + a[Math.floor((500 * n + 999) / 1000) - 1] +
    ',"p95":' + a[Math.floor((950 * n + 999) / 1000) - 1] +
    ',"p99":' + a[Math.floor((990 * n + 999) / 1000) - 1] + ',"max":' + a[n - 1] + '}';
}

/* ---- memory mode ---------------------------------------------------------- */

function memoryRound(n, latency, lat) {
  const t = new Tree();
  const ns = [0, 0, 0, 0, 0];
  let t0, tick = 0n;
  const scans = Math.floor(n / SCAN_LEN);

  t0 = nowNs();
  for (let i = 0; i < n; i++) {
    if (latency) tick = nowNs();
    const k = keyOf(i);
    if (!treePut(t, k, valOf(k))) die('duplicate insert');
    if (latency) lat[0][i] = Number(nowNs() - tick);
  }
  ns[0] = Number(nowNs() - t0);
  const inserted = treeShape(t);

  let hits = 0;
  let lookupFnv = FNV_INIT;
  t0 = nowNs();
  for (let j = 0; j < n; j++) {
    if (latency) tick = nowNs();
    const k = j % 4 === 3 ? keyOf(n + j) : keyOf(j);
    const v = treeGet(t, k);
    if (v >= 0) {
      hits++;
      lookupFnv = fnv(lookupFnv, v);
    }
    if (latency) lat[1][j] = Number(nowNs() - tick);
  }
  ns[1] = Number(nowNs() - t0);

  let entries = 0;
  const scanFnv = { fnv: FNV_INIT };
  t0 = nowNs();
  for (let j = 0; j < scans; j++) {
    if (latency) tick = nowNs();
    entries += treeScan(t, keyOf(j * 7919 % n), SCAN_LEN, scanFnv);
    if (latency) lat[2][j] = Number(nowNs() - tick);
  }
  ns[2] = Number(nowNs() - t0);

  const fullFnv = { fnv: FNV_INIT };
  t0 = nowNs();
  const full = treeScan(t, 0, Infinity, fullFnv);
  ns[3] = Number(nowNs() - t0);

  let removed = 0;
  t0 = nowNs();
  for (let j = 0; j < n; j += 2) {
    if (latency) tick = nowNs();
    removed += treeDel(t, keyOf(j)) ? 1 : 0;
    if (latency) lat[3][j / 2] = Number(nowNs() - tick);
  }
  ns[4] = Number(nowNs() - t0);
  const deleted = treeShape(t);
  treeFree(t);

  out += '{"ns":{"insert":' + ns[0] + ',"lookup":' + ns[1] + ',"scan":' + ns[2] + ',"full_scan":' + ns[3] +
    ',"delete":' + ns[4] + '},"check":{';
  printShape('inserted', inserted);
  out += ',"lookup":{"hits":' + hits + ',"fnv":' + lookupFnv + '},"scan":{"scans":' + scans + ',"entries":' +
    entries + ',"fnv":' + scanFnv.fnv + '},"full_scan":{"count":' + full + ',"fnv":' + fullFnv.fnv +
    '},"delete":{"removed":' + removed + '},';
  printShape('deleted', deleted);
  out += '}';
  if (latency) {
    out += ',"latency":{';
    printLatency('insert', lat[0], n);
    out += ',';
    printLatency('lookup', lat[1], n);
    out += ',';
    printLatency('scan', lat[2], scans);
    out += ',';
    printLatency('delete', lat[3], Math.floor((n + 1) / 2));
    out += '}';
  }
  out += '}';
}

/* ---- WAL mode ------------------------------------------------------------- */

class Wal {
  constructor() {
    this.fd = -1;
    this.group = 0;
    this.page = Buffer.alloc(PAGE);
    this.used = 0;
    this.records = 0;
    this.bytes = 0;
    this.fsyncs = 0;
    this.syncLat = null;
  }
}

function put64(p, at, x) {
  p.writeUInt32LE(x >>> 0, at);
  p.writeUInt32LE(Math.floor(x / TWO32) >>> 0, at + 4);
}

function get64(p, at) {
  return p.readUInt32LE(at) + p.readUInt32LE(at + 4) * TWO32;
}

function recordCheck(op, k, v, seq) {
  let h = FNV_INIT;
  h = fnv(h, WAL_MAGIC);
  h = fnv(h, op);
  h = fnv(h, k >>> 0);
  h = fnv(h, Math.floor(k / TWO32) >>> 0);
  h = fnv(h, v >>> 0);
  h = fnv(h, Math.floor(v / TWO32) >>> 0);
  return fnv(h, seq);
}

function encode(p, at, op, k, v, seq) {
  p.writeUInt32LE(WAL_MAGIC, at);
  p.writeUInt32LE(op, at + 4);
  put64(p, at + 8, k);
  put64(p, at + 16, v);
  p.writeUInt32LE(seq, at + 24);
  p.writeUInt32LE(recordCheck(op, k, v, seq), at + 28);
}

function writeAll(fd, p, len) {
  let at = 0;
  while (len > 0) {
    let w;
    try {
      w = fs.writeSync(fd, p, at, len);
    } catch (e) {
      if (e.code === 'EINTR') continue;
      die('WAL write failed');
    }
    if (w <= 0) die('WAL write failed');
    at += w;
    len -= w;
  }
}

function walFlush(w) {
  writeAll(w.fd, w.page, w.used);
  w.bytes += w.used;
  w.used = 0;
}

function walSync(w, latency) {
  const tick = latency ? nowNs() : 0n;
  walFlush(w);
  try {
    fs.fdatasyncSync(w.fd);
  } catch (e) {
    die('fdatasync failed');
  }
  if (latency) w.syncLat[w.fsyncs] = Number(nowNs() - tick);
  w.fsyncs++;
}

function walAppend(w, op, k, v, latency) {
  encode(w.page, w.used, op, k, v, w.records >>> 0);
  w.used += RECORD;
  w.records++;
  if (w.used === PAGE) walFlush(w);
  if (w.group && w.records % w.group === 0) walSync(w, latency);
}

function recover(path, res) {
  let fd;
  try {
    fd = fs.openSync(path, 'r');
  } catch (e) {
    die('cannot open the WAL for recovery');
  }
  const t = new Tree();
  const buf = Buffer.alloc(PAGE + RECORD);
  let have = 0;
  let records = 0;
  for (;;) {
    let r;
    try {
      r = fs.readSync(fd, buf, have, PAGE, null);
    } catch (e) {
      if (e.code === 'EINTR') continue;
      die('WAL read failed');
    }
    if (r === 0) break;
    have += r;
    let at = 0;
    while (have - at >= RECORD) {
      const op = buf.readUInt32LE(at + 4), seq = buf.readUInt32LE(at + 24);
      const k = get64(buf, at + 8), v = get64(buf, at + 16);
      if (buf.readUInt32LE(at) !== WAL_MAGIC || seq !== (records >>> 0) ||
          buf.readUInt32LE(at + 28) !== recordCheck(op, k, v, seq))
        die('corrupt WAL record');
      if (op === OP_PUT)
        treePut(t, k, v);
      else if (op === OP_DEL)
        treeDel(t, k);
      else
        die('unknown WAL operation');
      records++;
      at += RECORD;
    }
    buf.copy(buf, 0, at, have);
    have -= at;
  }
  try {
    fs.closeSync(fd);
  } catch (e) {
    die('close failed');
  }
  res.records = records;
  res.torn = have;
  const s = treeShape(t);
  treeFree(t);
  return s;
}

function walRound(n, dir, group, latency, lat, syncLat) {
  const path = dir + '/btree.wal';
  if (Buffer.byteLength(path) >= 4096) die('directory path too long');
  const w = new Wal();
  w.group = group;
  w.syncLat = syncLat;
  try {
    w.fd = fs.openSync(path, 'w', 0o600);
  } catch (e) {
    die('cannot create the WAL');
  }
  const t = new Tree();
  const ns = [0, 0];
  let tick = 0n, m = 0;

  let t0 = nowNs();
  for (let i = 0; i < n; i++, m++) {
    if (latency) tick = nowNs();
    const k = keyOf(i);
    walAppend(w, OP_PUT, k, valOf(k), latency);
    treePut(t, k, valOf(k));
    if (latency) lat[m] = Number(nowNs() - tick);
  }
  for (let j = 0; j < n; j += 2, m++) {
    if (latency) tick = nowNs();
    walAppend(w, OP_DEL, keyOf(j), 0, latency);
    treeDel(t, keyOf(j));
    if (latency) lat[m] = Number(nowNs() - tick);
  }
  if (group && w.records % group !== 0)
    walSync(w, latency);
  else
    walFlush(w);
  ns[0] = Number(nowNs() - t0);
  const live = treeShape(t);
  treeFree(t);

  /* The crash: the first TORN bytes of the next record reach the file. */
  const tail = Buffer.alloc(RECORD);
  encode(tail, 0, OP_PUT, keyOf(n), valOf(keyOf(n)), w.records >>> 0);
  writeAll(w.fd, tail, TORN);
  try {
    fs.closeSync(w.fd);
  } catch (e) {
    die('close failed');
  }

  const res = { records: 0, torn: 0 };
  t0 = nowNs();
  const recovered = recover(path, res);
  ns[1] = Number(nowNs() - t0);

  out += '{"ns":{"wal_write":' + ns[0] + ',"recovery":' + ns[1] + '},"check":{"written":{"records":' +
    w.records + ',"bytes":' + (w.bytes + TORN) + ',"fsyncs":' + w.fsyncs + '},';
  printShape('live', live);
  out += ',"recovered":{"records":' + res.records + ',"torn_bytes":' + res.torn + '},';
  printShape('recovered_tree', recovered);
  out += '}';
  if (latency) {
    out += ',"latency":{';
    printLatency('wal_write', lat, m);
    if (group) {
      out += ',';
      printLatency('fsync', syncLat, w.fsyncs);
    }
    out += '}';
  }
  out += '}';
}

const U64_MAX = 18446744073709551615n;

function parseU64(s) {
  if (s.length === 0) die('bad number');
  let v = 0n;
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c < 48 || c > 57 || v > (U64_MAX - 9n) / 10n) die('bad number');
    v = v * 10n + BigInt(c - 48);
  }
  return v;
}

function main(argv) {
  const argc = argv.length;
  const wal = argc === 6 && argv[1] === 'wal';
  if (!wal && !(argc === 4 && argv[1] === 'memory'))
    die('usage: btree memory N ROUNDS | btree wal N ROUNDS DIR GROUP');
  const nBig = parseU64(argv[2]), roundsBig = parseU64(argv[3]);
  const groupBig = wal ? parseU64(argv[5]) : 0n;
  if (nBig < BigInt(SCAN_LEN) || nBig > 10000000n || roundsBig < 1n)
    die('need 100 <= N <= 10000000 and ROUNDS >= 1');
  const n = Number(nBig);
  const rounds = Number(roundsBig);
  /* Above 2^53 the exact value no longer matters: records % group never
   * reaches 0, and the printed group comes from the exact BigInt. */
  const group = Number(groupBig);
  const mutations = n + Math.floor((n + 1) / 2);
  const lat = [];
  for (let i = 0; i < 4; i++) lat.push(new Float64Array(mutations + 1));
  out += '{"mode":"' + (wal ? 'wal' : 'memory') + '","n":' + nBig + ',"group":' + groupBig + ',"rounds":[';
  /* ROUNDS throughput rounds, then one round that times every operation. */
  for (let r = 0; r <= rounds; r++) {
    if (r === rounds) out += '],"latency_round":';
    else if (r) out += ',';
    if (wal)
      walRound(n, argv[4], group, r === rounds, lat[0], lat[1]);
    else
      memoryRound(n, r === rounds, lat);
  }
  out += '}\n';
  const line = out;
  out = '';
  const bytes = Buffer.from(line);
  let at = 0;
  try {
    while (at < bytes.length) at += fs.writeSync(1, bytes, at, bytes.length - at);
  } catch (e) {
    die('stdout write failed');
  }
}

main(process.argv.slice(1));
