"""Pure Python implementations; no crypto or compression library in measured code."""
import sys
import time
from pathlib import Path

K = (
0x428a2f98,0x71374491,0xB5C0FBCF,0xE9B5DBA5,0x3956C25B,0x59F111F1,0x923F82A4,0xAB1C5ED5,
0xD807AA98,0x12835B01,0x243185BE,0x550C7DC3,0x72BE5D74,0x80DEB1FE,0x9BDC06A7,0xC19BF174,
0xE49B69C1,0xEFBE4786,0x0FC19DC6,0x240CA1CC,0x2DE92C6F,0x4A7484AA,0x5CB0A9DC,0x76F988DA,
0x983E5152,0xA831C66D,0xB00327C8,0xBF597FC7,0xC6E00BF3,0xD5A79147,0x06CA6351,0x14292967,
0x27B70A85,0x2E1B2138,0x4D2C6DFC,0x53380D13,0x650A7354,0x766A0ABB,0x81C2C92E,0x92722C85,
0xA2BFE8A1,0xA81A664B,0xC24B8B70,0xC76C51A3,0xD192E819,0xD6990624,0xF40E3585,0x106AA070,
0x19A4C116,0x1E376C08,0x2748774C,0x34B0BCB5,0x391C0CB3,0x4ED8AA4A,0x5B9CCA4F,0x682E6FF3,
0x748F82EE,0x78A5636F,0x84C87814,0x8CC70208,0x90BEFFFA,0xA4506CEB,0xBEF9A3F7,0xC67178F2)
MASK = 0xffffffff

def ror(x, n):
    return ((x >> n) | (x << (32 - n))) & MASK

def sha256(data):
    h = [0x6a09e667,0xbb67ae85,0x3c6ef372,0xa54ff53a,0x510e527f,0x9b05688c,0x1f83d9ab,0x5be0cd19]
    n = len(data)
    total = ((n + 72) // 64) * 64
    bits = n * 8
    for block in range(0, total, 64):
        w = [0] * 64
        for i in range(16):
            for j in range(4):
                p = block + i * 4 + j
                b = data[p] if p < n else 128 if p == n else (bits >> ((total - 1 - p) * 8)) & 255 if p >= total - 8 else 0
                w[i] = (w[i] << 8) | b
        for i in range(16, 64):
            x, y = w[i-15], w[i-2]
            w[i] = (w[i-16] + (ror(x,7)^ror(x,18)^(x>>3)) + w[i-7] + (ror(y,17)^ror(y,19)^(y>>10))) & MASK
        a,b,c,d,e,f,g,z = h
        for i in range(64):
            t1 = (z + (ror(e,6)^ror(e,11)^ror(e,25)) + ((e&f)^((~e)&g)) + K[i] + w[i]) & MASK
            t2 = ((ror(a,2)^ror(a,13)^ror(a,22)) + ((a&b)^(a&c)^(b&c))) & MASK
            z,g,f,e,d,c,b,a = g,f,e,(d+t1)&MASK,c,b,a,(t1+t2)&MASK
        h = [(v+x)&MASK for v,x in zip(h,(a,b,c,d,e,f,g,z))]
    return ''.join(f'{x:08x}' for x in h)

def crc32(data):
    table = []
    for i in range(256):
        c = i
        for _ in range(8):
            c = (c >> 1) ^ (0xedb88320 if c & 1 else 0)
        table.append(c)
    c = MASK
    for b in data:
        c = table[(c ^ b) & 255] ^ (c >> 8)
    return f'{c ^ MASK:08x}'

def fnv1a(data):
    h = 2166136261
    for b in data:
        h = ((h ^ b) * 16777619) & MASK
    return f'{h:08x}'

def extension(out, n):
    while n >= 255:
        out.append(255)
        n -= 255
    out.append(n)

def compress(data):
    out = bytearray()
    n, anchor, pos = len(data), 0, 0
    table = [0] * 4096
    while pos + 12 <= n:
        word = data[pos] | (data[pos+1] << 8) | (data[pos+2] << 16) | (data[pos+3] << 24)
        slot = ((word * 2654435761) & MASK) >> 20
        previous = table[slot]
        table[slot] = pos + 1
        if not previous:
            pos += 1
            continue
        candidate = previous - 1
        offset = pos - candidate
        if offset > 65535 or data[candidate:candidate+4] != data[pos:pos+4]:
            pos += 1
            continue
        start, length = pos, 4
        while pos + length < n - 5 and data[candidate+length] == data[pos+length]:
            length += 1
        pos += length
        lit, extra = start-anchor, length-4
        out.append((min(lit,15)<<4) | min(extra,15))
        if lit >= 15:
            extension(out, lit-15)
        out.extend(data[anchor:start])
        out.extend((offset & 255, offset >> 8))
        if extra >= 15:
            extension(out, extra-15)
        anchor = pos
    lit = n-anchor
    out.append(min(lit,15)<<4)
    if lit >= 15:
        extension(out,lit-15)
    out.extend(data[anchor:])
    return out

def decompress(data):
    out = bytearray()
    p, n = 0, len(data)
    while p < n:
        token = data[p]
        p += 1
        lit = token >> 4
        if lit == 15:
            while True:
                x = data[p]
                p += 1
                lit += x
                if x != 255:
                    break
        if lit > n-p:
            raise ValueError('bad literals')
        out.extend(data[p:p+lit])
        p += lit
        if p == n:
            return out
        offset = data[p] | (data[p+1] << 8)
        p += 2
        if not offset or offset > len(out):
            raise ValueError('bad offset')
        length = (token & 15) + 4
        if length == 19:
            while True:
                x = data[p]
                p += 1
                length += x
                if x != 255:
                    break
        for _ in range(length):
            out.append(out[-offset])
    return out

def main():
    import json
    args = sys.argv
    if len(args) not in (6, 7):
        raise SystemExit(2)
    data = Path(args[1]).read_bytes()
    op, warmup, samples = map(int,args[2:5])
    if op not in range(4) or warmup < 0 or samples < 1:
        raise SystemExit(2)
    times, digest = [], ''
    for i in range(warmup + samples):
        start = time.perf_counter_ns()
        if op == 0:
            digest = sha256(data)
        elif op == 1:
            digest = crc32(data)
        elif op == 2:
            digest = fnv1a(data)
        else:
            compressed = compress(data)
            output = decompress(compressed)
        elapsed = time.perf_counter_ns() - start
        if op == 3:
            if output != data:
                raise ValueError('roundtrip mismatch')
        elif digest != args[5]:
            raise ValueError(f'digest mismatch: {digest}')
        if i >= warmup:
            times.append(elapsed)
    if op == 3 and len(args) == 7:
        Path(args[6]).write_bytes(compressed)
    print(json.dumps({'digest': digest, 'ns_per_step': times}))

if __name__ == '__main__':
    main()
