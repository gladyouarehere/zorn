'use strict';
// Thompson NFA simulation, lazily built DFA, and source lexer (README.md).
// usage: node bench.js OP PROGRAM INPUT, where OP is nfa, dfa or lex (lex ignores PROGRAM).
const fs = require('fs');

const OP_MATCH = 0, OP_RANGE = 1, OP_SPLIT = 2, OP_JMP = 3;
const DFA_LIMIT = 10000;
const TABLE_SIZE = 2 * DFA_LIMIT;

class Nfa {
  constructor(p) {
    this.ok = false;
    if (p.length < 8 || p[0] !== 0x5a || p[1] !== 0x52 || p[2] !== 0x58 || p[3] !== 0x31) return;
    const n = p[4] | p[5] << 8;
    const start = p[6] | p[7] << 8;
    if (!n || start >= n || p.length !== 8 + n * 8) return;
    this.n = n;
    this.start = start;
    this.op = new Uint8Array(n);
    this.lo = new Uint8Array(n);
    this.hi = new Uint8Array(n);
    this.x = new Uint32Array(n);
    this.y = new Uint32Array(n);
    this.mark = new Uint32Array(n);   // visited marks of the current closure
    this.gen = 0;
    this.stack = new Uint32Array(n);
    for (let i = 0; i < n; ++i) {
      const q = 8 + i * 8;
      this.op[i] = p[q];
      this.lo[i] = p[q + 1];
      this.hi[i] = p[q + 2];
      this.x[i] = p[q + 4] | p[q + 5] << 8;
      this.y[i] = p[q + 6] | p[q + 7] << 8;
      if (this.op[i] > OP_JMP || this.x[i] >= n || this.y[i] >= n) return;
    }
    this.ok = true;
  }

  nextGen() {
    if (++this.gen === 0x100000000) {
      this.mark.fill(0);
      this.gen = 1;
    }
  }

  // Add the closure of s to list (RANGE and MATCH states only); returns the new length.
  add(s, list, len) {
    // Marking on push keeps every state on the stack at most once.
    const mark = this.mark, stack = this.stack, op = this.op, gen = this.gen;
    let top = 0;
    if (mark[s] === gen) return len;
    mark[s] = gen;
    stack[top++] = s;
    while (top) {
      s = stack[--top];
      const o = op[s];
      if (o === OP_SPLIT) {
        const a = this.x[s], b = this.y[s];
        if (mark[a] !== gen) { mark[a] = gen; stack[top++] = a; }
        if (mark[b] !== gen) { mark[b] = gen; stack[top++] = b; }
      } else if (o === OP_JMP) {
        const a = this.x[s];
        if (mark[a] !== gen) { mark[a] = gen; stack[top++] = a; }
      } else {
        list[len++] = s;
      }
    }
    return len;
  }
}

function rxNfa(prog, inp) {
  const m = new Nfa(prog);
  if (!m.ok) return null;
  const op = m.op, lo = m.lo, hi = m.hi, x = m.x;
  let cur = new Uint32Array(m.n), nxt = new Uint32Array(m.n);
  const n = inp.length;
  let lines = 0, matched = 0, linesum = 0, steps = 0;
  let pos = 0;
  while (pos < n) {
    ++lines;
    m.nextGen();
    let len = m.add(m.start, cur, 0);
    let accept = false;
    for (let i = 0; i < len; ++i) if (op[cur[i]] === OP_MATCH) accept = true;
    while (pos < n && inp[pos] !== 10 && !accept) {
      const c = inp[pos++];
      m.nextGen();
      let nextLen = 0;
      for (let i = 0; i < len; ++i) {
        const s = cur[i];
        if (op[s] !== OP_RANGE) continue;
        ++steps;
        if (lo[s] <= c && c <= hi[s]) nextLen = m.add(x[s], nxt, nextLen);
      }
      nextLen = m.add(m.start, nxt, nextLen);
      for (let i = 0; i < nextLen; ++i) if (op[nxt[i]] === OP_MATCH) accept = true;
      const t = cur; cur = nxt; nxt = t;
      len = nextLen;
    }
    if (accept) { ++matched; linesum += lines; }
    const nl = pos < n ? inp.indexOf(10, pos) : -1;
    pos = nl >= 0 ? nl + 1 : n;
  }
  return [lines, matched, linesum, steps];
}

class Dfa {
  constructor(m) {
    this.m = m;
    this.trans = new Int32Array(DFA_LIMIT * 256);    // states * 256, -1 = not built yet
    this.offset = new Uint32Array(DFA_LIMIT + 1);    // states + 1 offsets into members
    this.members = new Uint32Array(Math.max(m.n, 1024));
    this.accept = new Uint8Array(DFA_LIMIT);
    this.table = new Int32Array(TABLE_SIZE).fill(-1); // open addressing, 2 * DFA_LIMIT slots
    this.count = 0;
    this.used = 0;
  }

  // Intern the sorted set; returns its state id or -1 at the limit.
  intern(set, len) {
    const view = set.subarray(0, len);
    view.sort();
    let h = 2166136261;
    for (let i = 0; i < len; ++i) h = Math.imul(h ^ set[i], 16777619) >>> 0;
    const members = this.members, offset = this.offset;
    for (let slot = h % TABLE_SIZE; ; slot = (slot + 1) % TABLE_SIZE) {
      let id = this.table[slot];
      if (id < 0) {
        if (this.count === DFA_LIMIT) return -1;
        id = this.count++;
        this.table[slot] = id;
        if (this.used + len > this.members.length) {
          let size = this.members.length * 2;
          while (size < this.used + len) size *= 2;
          const grown = new Uint32Array(size);
          grown.set(this.members);
          this.members = grown;
        }
        this.members.set(view, this.used);
        this.used += len;
        offset[id + 1] = this.used;
        let acc = 0;
        const op = this.m.op;
        for (let i = 0; i < len; ++i) if (op[set[i]] === OP_MATCH) acc = 1;
        this.accept[id] = acc;
        this.trans.fill(-1, id * 256, id * 256 + 256);
        return id;
      }
      const a = offset[id], b = offset[id + 1];
      if (b - a === len) {
        let same = true;
        for (let i = 0; i < len; ++i) if (members[a + i] !== set[i]) { same = false; break; }
        if (same) return id;
      }
    }
  }
}

function rxDfa(prog, inp) {
  const m = new Nfa(prog);
  if (!m.ok) return null;
  const op = m.op, lo = m.lo, hi = m.hi, x = m.x;
  const set = new Uint32Array(m.n);
  const d = new Dfa(m);
  const trans = d.trans, offset = d.offset, accept = d.accept;
  m.nextGen();
  const initial = d.intern(set, m.add(m.start, set, 0));
  const n = inp.length;
  let lines = 0, matched = 0, linesum = 0;
  let pos = 0;
  while (pos < n) {
    ++lines;
    let s = initial;
    while (pos < n && inp[pos] !== 10 && !accept[s]) {
      const c = inp[pos++];
      let t = trans[s * 256 + c];
      if (t < 0) {
        m.nextGen();
        let len = 0;
        const members = d.members;
        for (let i = offset[s]; i < offset[s + 1]; ++i) {
          const q = members[i];
          if (op[q] === OP_RANGE && lo[q] <= c && c <= hi[q]) len = m.add(x[q], set, len);
        }
        len = m.add(m.start, set, len);
        t = d.intern(set, len);
        if (t < 0) return null;
        trans[s * 256 + c] = t;
      }
      s = t;
    }
    if (accept[s]) { ++matched; linesum += lines; }
    const nl = pos < n ? inp.indexOf(10, pos) : -1;
    pos = nl >= 0 ? nl + 1 : n;
  }
  return [lines, matched, linesum, d.count];
}

// --- Lexer ---------------------------------------------------------------

const K_IDENT = 1, K_KEYWORD = 2, K_INT = 3, K_FLOAT = 4, K_STRING = 5, K_PUNCT = 6, K_COMMENT = 7;
// Byte classes: 1 identifier start, 2 digit, 4 whitespace, 8 single-byte punctuation.
const C_ALPHA = 1, C_DIGIT = 2, C_SPACE = 4, C_PUNCT = 8;

function classes() {
  const t = new Uint8Array(256);
  for (let c = 65; c <= 90; ++c) t[c] = t[c + 32] = C_ALPHA;
  t[95] = C_ALPHA;
  for (let c = 48; c <= 57; ++c) t[c] = C_DIGIT;
  t[32] = t[9] = t[13] = t[10] = C_SPACE;
  const punct = '{}()[],;:.+-*/%<>=!&|^~?@#';
  for (let i = 0; i < punct.length; ++i) t[punct.charCodeAt(i)] = C_PUNCT;
  return t;
}

// Keywords packed little-endian into an integer (all are at most 6 bytes).
function keyword(s, start, len) {
  if (len > 6) return false;
  let w = 0;
  for (let i = len; i-- > 0;) w = w * 256 + s[start + i];
  return w === 28262 || w === 7628140 || w === 7632237 || w === 26217 || w === 1702063205 || w === 435610544247
    || w === 7499622 || w === 28265 || w === 121437875889522 || w === 127970521019507 || w === 1819043171
    || w === 1702195828 || w === 435728179558 || w === 1819047278 || w === 448345170285 || w === 500186443369;
}

// Two-byte operators as first + 256 * second.
function punct2(pair) {
  return pair === 15917 || pair === 15677 || pair === 15649 || pair === 15676 || pair === 15678 || pair === 9766
    || pair === 31868 || pair === 11822 || pair === 15659 || pair === 15661 || pair === 15658 || pair === 15663
    || pair === 14906 || pair === 15933;
}

// Returns ['ok', tokens, hash, c1..c7] or ['error', offset].
function lex(inp) {
  const t = classes();
  const n = inp.length;
  let h = 2166136261;
  let tokens = 0;
  const counts = [0, 0, 0, 0, 0, 0, 0, 0];
  let pos = 0;
  while (pos < n) {
    const c = inp[pos];
    const cls = t[c];
    const start = pos;
    let kind;
    if (cls === C_SPACE) { ++pos; continue; }
    if (c === 47 && pos + 1 < n && inp[pos + 1] === 47) {
      while (pos < n && inp[pos] !== 10) ++pos;
      kind = K_COMMENT;
    } else if (cls === C_ALPHA) {
      ++pos;
      while (pos < n && (t[inp[pos]] & (C_ALPHA | C_DIGIT))) ++pos;
      kind = keyword(inp, start, pos - start) ? K_KEYWORD : K_IDENT;
    } else if (cls === C_DIGIT) {
      kind = K_INT;
      while (pos < n && t[inp[pos]] === C_DIGIT) ++pos;
      if (pos + 1 < n && inp[pos] === 46 && t[inp[pos + 1]] === C_DIGIT) {
        pos += 2;
        while (pos < n && t[inp[pos]] === C_DIGIT) ++pos;
        kind = K_FLOAT;
      }
      if (pos < n && (inp[pos] | 32) === 101) {
        let q = pos + 1;
        if (q < n && (inp[q] === 43 || inp[q] === 45)) ++q;
        if (q < n && t[inp[q]] === C_DIGIT) {
          pos = q;
          while (pos < n && t[inp[pos]] === C_DIGIT) ++pos;
          kind = K_FLOAT;
        }
      }
      while (pos < n && (t[inp[pos]] & (C_ALPHA | C_DIGIT))) ++pos;
    } else if (c === 34) {
      ++pos;
      for (;;) {
        if (pos >= n || inp[pos] === 10) return ['error', start];
        const d = inp[pos++];
        if (d === 34) break;
        if (d === 92) {
          if (pos >= n || inp[pos] === 10) return ['error', start];
          ++pos;
        }
      }
      kind = K_STRING;
    } else {
      if (pos + 1 < n && punct2(c + 256 * inp[pos + 1])) pos += 2;
      else if (cls === C_PUNCT) ++pos;
      else return ['error', start];
      kind = K_PUNCT;
    }
    ++tokens;
    ++counts[kind];
    h = Math.imul(h ^ kind, 16777619) >>> 0;
    h = Math.imul(h ^ start, 16777619) >>> 0;
    h = Math.imul(h ^ (pos - start), 16777619) >>> 0;
  }
  return ['ok', tokens, h, ...counts.slice(1)];
}

function main() {
  const argv = process.argv.slice(2);
  if (argv.length !== 3) process.exit(2);
  const op = argv[0] === 'nfa' ? 0 : argv[0] === 'dfa' ? 1 : argv[0] === 'lex' ? 2 : -1;
  if (op < 0) process.exit(2);
  let prog = null, input;
  try {
    if (op !== 2) prog = fs.readFileSync(argv[1]);
    input = fs.readFileSync(argv[2]);
  } catch (error) {
    process.exit(2);
  }
  const start = process.hrtime.bigint();
  const out = op === 0 ? rxNfa(prog, input) : op === 1 ? rxDfa(prog, input) : lex(input);
  const elapsed = process.hrtime.bigint() - start;
  if (out === null) {
    process.stderr.write('invalid program or DFA state limit\n');
    process.exitCode = 1;
    return;
  }
  process.stdout.write(out.join(' ') + ' ' + elapsed + '\n');
}

main();
