'use strict';
const fs = require('fs');
const { TextDecoder } = require('util');
class Invalid extends Error {}
class Reader {
  constructor(data) { this.data = data; this.pos = 0; }
  take(n) {
    if (!Number.isSafeInteger(n) || n < 0 || n > this.data.length - this.pos) throw new Invalid('truncated');
    const p = this.pos; this.pos += n; return this.data.subarray(p, this.pos);
  }
  byte() { return this.take(1)[0]; }
  be(n) { let x = 0; for (let i = 0; i < n; ++i) x = x * 256 + this.byte(); return x; }
  expect(bytes) { if (!this.take(bytes.length).equals(bytes)) throw new Invalid('tag'); }
  varint() {
    let x = 0;
    for (let i = 0; i < 5; ++i) {
      const b = this.byte();
      if (i === 4 && b > 15) throw new Invalid('overflow');
      x += (b & 127) * 2 ** (7 * i);
      if (b < 128) { if (i && b === 0) throw new Invalid('nonminimal'); return x; }
    }
    throw new Invalid('varint');
  }
  done() { return this.pos === this.data.length; }
}
class Writer {
  constructor() { this.data = Buffer.allocUnsafe(256); this.pos = 0; }
  ensure(n) {
    if (!Number.isSafeInteger(n) || n < 0 || n > 0xffffffff - this.pos) throw new Invalid('size');
    const need = this.pos + n;
    if (need > this.data.length) {
      let size = this.data.length;
      while (size < need) size = Math.min(0xffffffff, size * 2);
      const next = Buffer.allocUnsafe(size); this.data.copy(next, 0, 0, this.pos); this.data = next;
    }
  }
  byte(b) { this.ensure(1); this.data[this.pos++] = b; }
  be(value, n) { for (let i = n - 1; i >= 0; --i) this.byte(Math.floor(value / 2 ** (8 * i)) & 255); }
  append(bytes) { this.ensure(bytes.length); bytes.copy(this.data, this.pos); this.pos += bytes.length; }
  varint(x) { while (x >= 128) { this.byte((x % 128) | 128); x = Math.floor(x / 128); } this.byte(x); }
  result() { return this.data.subarray(0, this.pos); }
}
const textDecoder = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });
function textCheck(data) { try { textDecoder.decode(data); } catch (_) { throw new Invalid('utf8'); } }
function rawGet(r) {
  const id = r.be(4), len = r.be(4), text = r.take(len); textCheck(text);
  const values = [r.be(4), r.be(4), r.be(4)]; return { id, text, values };
}
function rawPut(w, v) { w.be(v.id, 4); w.be(v.text.length, 4); w.append(v.text); for (const x of v.values) w.be(x, 4); }
function mpUintPut(w, x) {
  if (x < 128) w.byte(x);
  else if (x < 256) { w.byte(0xcc); w.be(x, 1); }
  else if (x < 65536) { w.byte(0xcd); w.be(x, 2); }
  else { w.byte(0xce); w.be(x, 4); }
}
function mpUintGet(r) {
  const tag = r.byte(); if (tag < 128) return tag;
  const widths = { 204: [1, 128], 205: [2, 256], 206: [4, 65536] };
  if (!widths[tag]) throw new Invalid('integer');
  const [width, min] = widths[tag], x = r.be(width); if (x < min) throw new Invalid('nonminimal'); return x;
}
function mpTextPut(w, n) {
  if (n < 32) w.byte(0xa0 | n);
  else if (n < 256) { w.byte(0xd9); w.be(n, 1); }
  else if (n < 65536) { w.byte(0xda); w.be(n, 2); }
  else { w.byte(0xdb); w.be(n, 4); }
}
function mpTextGet(r) {
  const tag = r.byte(); if (tag >= 0xa0 && tag <= 0xbf) return tag & 31;
  const widths = { 217: [1, 32], 218: [2, 256], 219: [4, 65536] };
  if (!widths[tag]) throw new Invalid('text');
  const [width, min] = widths[tag], n = r.be(width); if (n < min) throw new Invalid('nonminimal'); return n;
}
function cbPut(w, major, x) {
  if (x < 24) w.byte(major * 32 + x);
  else if (x < 256) { w.byte(major * 32 + 24); w.be(x, 1); }
  else if (x < 65536) { w.byte(major * 32 + 25); w.be(x, 2); }
  else { w.byte(major * 32 + 26); w.be(x, 4); }
}
function cbGet(r, major) {
  const tag = r.byte(); if (tag >> 5 !== major) throw new Invalid('major');
  const x = tag & 31; if (x < 24) return x;
  const widths = { 24: [1, 24], 25: [2, 256], 26: [4, 65536] };
  if (!widths[x]) throw new Invalid('length');
  const [width, min] = widths[x], value = r.be(width); if (value < min) throw new Invalid('nonminimal'); return value;
}
const MP_ID = Buffer.from([0x83,0xa2,0x69,0x64]), MP_TEXT = Buffer.from([0xa4,0x74,0x65,0x78,0x74]),
  MP_VALUES = Buffer.from([0xa6,0x76,0x61,0x6c,0x75,0x65,0x73,0x93]),
  CB_ID = Buffer.from([0xa3,0x62,0x69,0x64]), CB_TEXT = Buffer.from([0x64,0x74,0x65,0x78,0x74]),
  CB_VALUES = Buffer.from([0x66,0x76,0x61,0x6c,0x75,0x65,0x73,0x83]), MASK = Buffer.from([0x12,0x34,0x56,0x78]);
function encode(fmt, input) {
  const r = new Reader(input), w = new Writer();
  while (!r.done()) {
    const begin = r.pos, v = rawGet(r);
    if (fmt === 'protobuf') {
      const body = new Writer(), packed = new Writer(); for (const x of v.values) packed.varint(x);
      body.byte(8); body.varint(v.id); body.byte(18); body.varint(v.text.length); body.append(v.text);
      body.byte(26); body.varint(packed.pos); body.append(packed.result());
      w.varint(body.pos); w.append(body.result());
    } else if (fmt === 'msgpack') {
      w.append(MP_ID); mpUintPut(w, v.id); w.append(MP_TEXT); mpTextPut(w, v.text.length); w.append(v.text);
      w.append(MP_VALUES); for (const x of v.values) mpUintPut(w, x);
    } else if (fmt === 'cbor') {
      w.append(CB_ID); cbPut(w, 0, v.id); w.append(CB_TEXT); cbPut(w, 3, v.text.length); w.append(v.text);
      w.append(CB_VALUES); for (const x of v.values) cbPut(w, 0, x);
    } else if (fmt === 'websocket') {
      const len = r.pos - begin; w.byte(0x82);
      if (len < 126) w.byte(0x80 | len); else if (len <= 65535) { w.byte(0xfe); w.be(len, 2); }
      else { w.byte(0xff); w.be(0, 4); w.be(len, 4); }
      w.append(MASK); for (let i = 0; i < len; ++i) w.byte(input[begin+i] ^ MASK[i & 3]);
    } else throw new Invalid('format');
  }
  return w.result();
}
function decode(fmt, input) {
  const r = new Reader(input), w = new Writer();
  while (!r.done()) {
    let id, text, values;
    if (fmt === 'protobuf') {
      const b = new Reader(r.take(r.varint())); b.expect(Buffer.from([8])); id = b.varint(); b.expect(Buffer.from([18]));
      text = b.take(b.varint()); textCheck(text); b.expect(Buffer.from([26])); const p = new Reader(b.take(b.varint()));
      values = [p.varint(), p.varint(), p.varint()]; if (!p.done() || !b.done()) throw new Invalid('trailing');
    } else if (fmt === 'msgpack') {
      r.expect(MP_ID); id = mpUintGet(r); r.expect(MP_TEXT); text = r.take(mpTextGet(r)); textCheck(text);
      r.expect(MP_VALUES); values = [mpUintGet(r), mpUintGet(r), mpUintGet(r)];
    } else if (fmt === 'cbor') {
      r.expect(CB_ID); id = cbGet(r, 0); r.expect(CB_TEXT); text = r.take(cbGet(r, 3)); textCheck(text);
      r.expect(CB_VALUES); values = [cbGet(r, 0), cbGet(r, 0), cbGet(r, 0)];
    } else if (fmt === 'websocket') {
      r.expect(Buffer.from([0x82])); const tag = r.byte(); if (!(tag & 128)) throw new Invalid('mask');
      let len = tag & 127;
      if (len === 126) { len = r.be(2); if (len < 126) throw new Invalid('length'); }
      else if (len === 127) { const high = r.be(4); len = r.be(4); if (high !== 0 || len < 65536) throw new Invalid('length'); }
      const mask = r.take(4), data = r.take(len), raw = Buffer.allocUnsafe(len);
      for (let i = 0; i < len; ++i) raw[i] = data[i] ^ mask[i & 3];
      const b = new Reader(raw), v = rawGet(b); if (!b.done()) throw new Invalid('payload'); ({ id, text, values } = v);
    } else throw new Invalid('format');
    rawPut(w, { id, text, values });
  }
  return w.result();
}
function main() {
  const [, , fmt, mode, inputPath, expectedPath, sampleArg, warmupArg] = process.argv;
  if (!['protobuf','msgpack','cbor','websocket'].includes(fmt) || !['encode','decode'].includes(mode)) process.exit(2);
  const samples = Number(sampleArg), warmup = Number(warmupArg), input = fs.readFileSync(inputPath);
  if (!Number.isInteger(samples) || samples < 1 || !Number.isInteger(warmup) || warmup < 0) process.exit(2);
  const reject = expectedPath === '-', expected = reject ? null : fs.readFileSync(expectedPath), times = [];
  for (let i = 0; i < warmup + samples; ++i) {
    const start = process.hrtime.bigint(); let output = null;
    try { output = (mode === 'encode' ? encode : decode)(fmt, input); } catch (e) { if (!(e instanceof Invalid)) throw e; }
    const elapsed = Number(process.hrtime.bigint() - start);
    if (reject ? output !== null : output === null || !output.equals(expected)) process.exit(1);
    if (i >= warmup) times.push(elapsed);
  }
  console.log(JSON.stringify(reject ? {rejected:true} : {ns_per_step:times}));
}
main();
