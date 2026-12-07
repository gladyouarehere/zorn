'use strict';
const fs = require('fs');
const K = [
  0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1,
  0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3,
  0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
  0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
  0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147,
  0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
  0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
  0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
  0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
  0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208,
  0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2
];
const ror = (x, n) => (x >>> n) | (x << (32 - n));
function sha256(data) {
  const h = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c,
    0x1f83d9ab, 0x5be0cd19
  ];
  const n = data.length, total = Math.floor((n + 72) / 64) * 64, bits = n * 8;
  for (let block = 0; block < total; block += 64) {
    const w = new Uint32Array(64);
    for (let i = 0; i < 16; i++) {
      for (let j = 0; j < 4; j++) {
        const p = block + i * 4 + j;
        const byte = p < n     ? data[p]
                     : p === n ? 128
                     : p >= total - 8
                         ? Math.floor(bits / 2 ** ((total - 1 - p) * 8)) % 256
                         : 0;
        w[i] = (w[i] << 8) | byte;
      }
    }
    for (let i = 16; i < 64; i++) {
      const x = w[i - 15], y = w[i - 2];
      w[i] = (w[i - 16] + (ror(x, 7) ^ ror(x, 18) ^ (x >>> 3)) + w[i - 7] +
              (ror(y, 17) ^ ror(y, 19) ^ (y >>> 10))) >>>
             0;
    }
    let [a, b, c, d, e, f, g, z] = h;
    for (let i = 0; i < 64; i++) {
      const t1 = (z + (ror(e, 6) ^ ror(e, 11) ^ ror(e, 25)) +
                  ((e & f) ^ ((~e) & g)) + K[i] + w[i]) >>>
                 0;
      const t2 = ((ror(a, 2) ^ ror(a, 13) ^ ror(a, 22)) +
                  ((a & b) ^ (a & c) ^ (b & c))) >>>
                 0;
      z = g;
      g = f;
      f = e;
      e = (d + t1) >>> 0;
      d = c;
      c = b;
      b = a;
      a = (t1 + t2) >>> 0;
    }
    const v = [ a, b, c, d, e, f, g, z ];
    for (let i = 0; i < 8; i++)
      h[i] = (h[i] + v[i]) >>> 0;
  }
  return h.map(x => (x >>> 0).toString(16).padStart(8, '0')).join('');
}
function crc32(data) {
  const t = new Uint32Array(256);
  for (let i = 0; i < 256; i++) {
    let c = i;
    for (let j = 0; j < 8; j++)
      c = (c >>> 1) ^ ((c & 1) ? 0xedb88320 : 0);
    t[i] = c;
  }
  let c = 0xffffffff;
  for (let i = 0; i < data.length; i++)
    c = t[(c ^ data[i]) & 255] ^ (c >>> 8);
  return ((c ^ 0xffffffff) >>> 0).toString(16).padStart(8, '0');
}
function fnv1a(data) {
  let h = 2166136261;
  for (let i = 0; i < data.length; i++)
    h = Math.imul(h ^ data[i], 16777619);
  return (h >>> 0).toString(16).padStart(8, '0');
}
function compress(data, out) {
  const n = data.length;
  let anchor = 0, pos = 0, o = 0;
  const table = new Uint32Array(4096);
  function ext(n) {
    while (n >= 255) {
      out[o++] = 255;
      n -= 255;
    }
    out[o++] = n;
  }
  while (pos + 12 <= n) {
    const word = data[pos] | (data[pos + 1] << 8) | (data[pos + 2] << 16) |
                 (data[pos + 3] << 24);
    const slot = Math.imul(word, 2654435761) >>> 20, previous = table[slot];
    table[slot] = pos + 1;
    if (!previous) {
      pos++;
      continue;
    }
    const candidate = previous - 1, offset = pos - candidate;
    if (offset > 65535 || data[candidate] !== data[pos] ||
        data[candidate + 1] !== data[pos + 1] ||
        data[candidate + 2] !== data[pos + 2] ||
        data[candidate + 3] !== data[pos + 3]) {
      pos++;
      continue;
    }
    const start = pos;
    let len = 4;
    while (pos + len < n - 5 && data[candidate + len] === data[pos + len])
      len++;
    pos += len;
    const lit = start - anchor, extra = len - 4;
    out[o++] = (Math.min(lit, 15) << 4) | Math.min(extra, 15);
    if (lit >= 15)
      ext(lit - 15);
    for (let i = anchor; i < start; i++)
      out[o++] = data[i];
    out[o++] = offset & 255;
    out[o++] = offset >>> 8;
    if (extra >= 15)
      ext(extra - 15);
    anchor = pos;
  }
  const lit = n - anchor;
  out[o++] = Math.min(lit, 15) << 4;
  if (lit >= 15)
    ext(lit - 15);
  for (let i = anchor; i < n; i++)
    out[o++] = data[i];
  return o;
}
function decompress(data, n, out) {
  let p = 0, o = 0;
  while (p < n) {
    const token = data[p++];
    let lit = token >>> 4;
    if (lit === 15) {
      let x;
      do {
        if (p === n)
          return -1;
        x = data[p++];
        lit += x;
      } while (x === 255);
    }
    if (lit > n - p || lit > out.length - o)
      return -1;
    for (let i = 0; i < lit; i++)
      out[o++] = data[p++];
    if (p === n)
      return o;
    if (n - p < 2)
      return -1;
    const off = data[p] | (data[p + 1] << 8);
    p += 2;
    if (!off || off > o)
      return -1;
    let len = (token & 15) + 4;
    if (len === 19) {
      let x;
      do {
        if (p === n)
          return -1;
        x = data[p++];
        len += x;
      } while (x === 255);
    }
    if (len > out.length - o)
      return -1;
    for (let i = 0; i < len; i++) {
      out[o] = out[o - off];
      o++;
    }
  }
  return o;
}
function main() {
  const a = process.argv.slice(2);
  if (a.length !== 5 && a.length !== 6)
    process.exit(2);
  const data = fs.readFileSync(a[0]), op = Number(a[1]), warm = Number(a[2]),
        samples = Number(a[3]);
  if (!Number.isInteger(op) || op < 0 || op > 3 || !Number.isInteger(warm) ||
      warm < 0 || !Number.isInteger(samples) || samples < 1)
    process.exit(2);
  const compressed = Buffer.allocUnsafe(data.length * 2 + 64),
        out = Buffer.allocUnsafe(data.length), times = [];
  let digest = '', clen = 0;
  for (let i = 0; i < warm + samples; i++) {
    const start = process.hrtime.bigint();
    let olen = 0;
    if (op === 0)
      digest = sha256(data);
    else if (op === 1)
      digest = crc32(data);
    else if (op === 2)
      digest = fnv1a(data);
    else {
      clen = compress(data, compressed);
      olen = decompress(compressed, clen, out);
    }
    const elapsed = Number(process.hrtime.bigint() - start);
    if (op === 3) {
      if (olen !== data.length || !out.equals(data))
        throw Error('roundtrip mismatch');
    } else if (digest !== a[4])
      throw Error('digest mismatch: ' + digest);
    if (i >= warm)
      times.push(elapsed);
  }
  if (op === 3 && a.length === 6)
    fs.writeFileSync(a[5], compressed.subarray(0, clen));
  console.log(JSON.stringify({digest, ns_per_step : times}));
}
main();
