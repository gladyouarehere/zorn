// Pure byte algorithms; the host supplies input and verifies each completed sample.
struct State {
    input: Bytes,
    compressed: Bytes,
    output: Bytes,
    operation: u32,
    digest: [u32; 8],
    valid: bool,
}
cell byte_bench { state: State; caps: []; }
fn byte_bench.init() -> State {
    return State { input: bytes_new(), compressed: bytes_new(), output: bytes_new(),
                   operation: 0, digest: [0; 8], valid: false };
}

fn ror(x: u32, n: u32) -> u32 { return (x >> n) | (x << (32u32 - n)); }
fn sum2(a: u32, b: u32) -> u32 { return wrapping_add(a, b); }

// FIPS 180-4 SHA-256, with padding read virtually instead of copying the input.
fn sha256(in data: Bytes) -> [u32; 8] {
    let k: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2];
    let mut h: [u32; 8] = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
                            0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let n = bytes_len(in data);
    let total = ((n + 72usize) / 64usize) * 64usize;
    let bits = cast<u64>(n) * 8u64;
    for block in 0usize..(total / 64usize) {
        let mut w: [u32; 64] = [0; 64];
        for i in 0usize..16usize {
            let mut word = 0u32;
            for j in 0usize..4usize {
                let pos = block * 64usize + i * 4usize + j;
                let mut byte = 0u32;
                if pos < n { byte = cast<u32>(bytes_get(in data, pos)); }
                else if pos == n { byte = 128; }
                else if pos >= total - 8usize {
                    let shift = cast<u32>((total - 1usize - pos) * 8usize);
                    byte = truncate<u32>((bits >> shift) & 255u64);
                }
                word = (word << 8u32) | byte;
            }
            w[i] = word;
        }
        for i in 16usize..64usize {
            let x = w[i - 15usize];
            let y = w[i - 2usize];
            let s0 = ror(x, 7) ^ ror(x, 18) ^ (x >> 3u32);
            let s1 = ror(y, 17) ^ ror(y, 19) ^ (y >> 10u32);
            w[i] = sum2(sum2(w[i - 16usize], s0), sum2(w[i - 7usize], s1));
        }
        let mut a = h[0]; let mut b = h[1]; let mut c = h[2]; let mut d = h[3];
        let mut e = h[4]; let mut f = h[5]; let mut g = h[6]; let mut z = h[7];
        for i in 0usize..64usize {
            let s1 = ror(e, 6) ^ ror(e, 11) ^ ror(e, 25);
            let ch = (e & f) ^ ((~e) & g);
            let t1 = sum2(sum2(sum2(z, s1), sum2(ch, k[i])), w[i]);
            let s0 = ror(a, 2) ^ ror(a, 13) ^ ror(a, 22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = sum2(s0, maj);
            z = g; g = f; f = e; e = sum2(d, t1);
            d = c; c = b; b = a; a = sum2(t1, t2);
        }
        h[0] = sum2(h[0], a); h[1] = sum2(h[1], b);
        h[2] = sum2(h[2], c); h[3] = sum2(h[3], d);
        h[4] = sum2(h[4], e); h[5] = sum2(h[5], f);
        h[6] = sum2(h[6], g); h[7] = sum2(h[7], z);
    }
    return h;
}

fn crc32(in data: Bytes) -> u32 {
    let mut table: [u32; 256] = [0; 256];
    // Avoid the GCC nested counted-loop stall recorded in tk-79ec9f.
    let mut index = 0usize;
    while index < 256usize {
        let mut c = cast<u32>(index);
        let mut bit = 0usize;
        while bit < 8usize {
            if (c & 1u32) != 0 { c = (c >> 1u32) ^ 0xedb88320u32; }
            else { c = c >> 1u32; }
            bit += 1usize;
        }
        table[index] = c;
        index += 1usize;
    }
    let mut crc = 0xffffffffu32;
    for i in 0usize..bytes_len(in data) {
        let slot = cast<usize>((crc ^ cast<u32>(bytes_get(in data, i))) & 255u32);
        crc = table[slot] ^ (crc >> 8u32);
    }
    return crc ^ 0xffffffffu32;
}
fn fnv1a(in data: Bytes) -> u32 {
    let mut hash = 2166136261u32;
    for i in 0usize..bytes_len(in data) {
        hash = wrapping_mul(hash ^ cast<u32>(bytes_get(in data, i)), 16777619u32);
    }
    return hash;
}

// LZ4 raw block encoding with a 4096-slot hash table. The final five bytes
// are literals and matches start at least 12 bytes before the end.
fn extension(inout target: Bytes, length: usize) -> void {
    let mut remaining = length;
    while remaining >= 255usize { bytes_push(inout target, 255u8); remaining -= 255usize; }
    bytes_push(inout target, cast<u8>(remaining));
}
fn compress(in data: Bytes, inout target: Bytes) -> void {
    bytes_clear(inout target);
    let n = bytes_len(in data);
    let mut table: [u32; 4096] = [0; 4096];
    let mut anchor = 0usize;
    let mut pos = 0usize;
    while pos + 12usize <= n {
        let word = cast<u32>(bytes_get(in data, pos)) |
                   (cast<u32>(bytes_get(in data, pos + 1usize)) << 8u32) |
                   (cast<u32>(bytes_get(in data, pos + 2usize)) << 16u32) |
                   (cast<u32>(bytes_get(in data, pos + 3usize)) << 24u32);
        let slot = cast<usize>(wrapping_mul(word, 2654435761u32) >> 20u32);
        let previous = table[slot];
        table[slot] = cast<u32>(pos + 1usize);
        if previous == 0u32 { pos += 1usize; continue; }
        let candidate = cast<usize>(previous - 1u32);
        let offset = pos - candidate;
        if offset > 65535usize || bytes_get(in data, candidate) != bytes_get(in data, pos) ||
           bytes_get(in data, candidate + 1usize) != bytes_get(in data, pos + 1usize) ||
           bytes_get(in data, candidate + 2usize) != bytes_get(in data, pos + 2usize) ||
           bytes_get(in data, candidate + 3usize) != bytes_get(in data, pos + 3usize) {
            pos += 1usize;
            continue;
        }
        let start = pos;
        let mut length = 4usize;
        while pos + length < n - 5usize &&
              bytes_get(in data, candidate + length) == bytes_get(in data, pos + length) {
            length += 1usize;
        }
        pos += length;
        let literals = start - anchor;
        let match_extra = length - 4usize;
        let mut high = literals;
        let mut low = match_extra;
        if high > 15usize { high = 15usize; }
        if low > 15usize { low = 15usize; }
        bytes_push(inout target, cast<u8>((high << 4u32) | low));
        if literals >= 15usize { extension(inout target, literals - 15usize); }
        for i in anchor..start { bytes_push(inout target, bytes_get(in data, i)); }
        bytes_push(inout target, truncate<u8>(offset));
        bytes_push(inout target, truncate<u8>(offset >> 8u32));
        if match_extra >= 15usize { extension(inout target, match_extra - 15usize); }
        anchor = pos;
    }
    let literals = n - anchor;
    let mut high = literals;
    if high > 15usize { high = 15usize; }
    bytes_push(inout target, cast<u8>(high << 4u32));
    if literals >= 15usize { extension(inout target, literals - 15usize); }
    for i in anchor..n { bytes_push(inout target, bytes_get(in data, i)); }
}
fn decompress(in source: Bytes, inout output: Bytes) -> bool {
    bytes_clear(inout output);
    let n = bytes_len(in source);
    let mut pos = 0usize;
    while pos < n {
        let token = bytes_get(in source, pos); pos += 1usize;
        let mut literals = cast<usize>(token >> 4u32);
        if literals == 15usize {
            let mut part = 255u8;
            while part == 255u8 {
                if pos == n { return false; }
                part = bytes_get(in source, pos); pos += 1usize;
                literals += cast<usize>(part);
            }
        }
        if literals > n - pos { return false; }
        for i in 0usize..literals { bytes_push(inout output, bytes_get(in source, pos + i)); }
        pos += literals;
        if pos == n { return true; }
        if n - pos < 2usize { return false; }
        let offset = cast<usize>(bytes_get(in source, pos)) | (cast<usize>(bytes_get(in source, pos + 1usize)) << 8u32);
        pos += 2usize;
        if offset == 0usize || offset > bytes_len(in output) { return false; }
        let mut length = cast<usize>(token & 15u8) + 4usize;
        if length == 19usize {
            let mut part = 255u8;
            while part == 255u8 {
                if pos == n { return false; }
                part = bytes_get(in source, pos); pos += 1usize;
                length += cast<usize>(part);
            }
        }
        for i in 0usize..length {
            let value = bytes_get(in output, bytes_len(in output) - offset);
            bytes_push(inout output, value);
        }
    }
    return true;
}
fn byte_bench.step(inout s: State, dt: f64) -> void {
    s.valid = true;
    if s.operation == 0 { s.digest = sha256(in s.input); }
    else if s.operation == 1 { s.digest[0] = crc32(in s.input); }
    else if s.operation == 2 { s.digest[0] = fnv1a(in s.input); }
    else {
        compress(in s.input, inout s.compressed);
        s.valid = decompress(in s.compressed, inout s.output);
    }
}
