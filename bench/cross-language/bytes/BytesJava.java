import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Arrays;

public final class BytesJava {
  private static final int[] K = {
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
      0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2};
  private static String hex(int n) { return String.format("%08x", n); }
  private static int[] sha256(byte[] data) {
    int[] h = {0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
               0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19};
    int n = data.length, total = ((n + 72) / 64) * 64;
    long bits = (long)n * 8;
    for (int block = 0; block < total; block += 64) {
      int[] w = new int[64];
      for (int i = 0; i < 16; i++)
        for (int j = 0; j < 4; j++) {
          int p = block + i * 4 + j;
          int v = p < n    ? (data[p] & 255)
                  : p == n ? 128
                  : p >= total - 8
                      ? (int)((bits >>> ((total - 1 - p) * 8)) & 255)
                      : 0;
          w[i] = (w[i] << 8) | v;
        }
      for (int i = 16; i < 64; i++) {
        int x = w[i - 15], y = w[i - 2];
        w[i] = w[i - 16] +
               (Integer.rotateRight(x, 7) ^ Integer.rotateRight(x, 18) ^
                (x >>> 3)) +
               w[i - 7] +
               (Integer.rotateRight(y, 17) ^ Integer.rotateRight(y, 19) ^
                (y >>> 10));
      }
      int a = h[0], b = h[1], c = h[2], d = h[3], e = h[4], f = h[5], g = h[6],
          z = h[7];
      for (int i = 0; i < 64; i++) {
        int t1 = z +
                 (Integer.rotateRight(e, 6) ^ Integer.rotateRight(e, 11) ^
                  Integer.rotateRight(e, 25)) +
                 ((e & f) ^ ((~e) & g)) + K[i] + w[i];
        int t2 = (Integer.rotateRight(a, 2) ^ Integer.rotateRight(a, 13) ^
                  Integer.rotateRight(a, 22)) +
                 ((a & b) ^ (a & c) ^ (b & c));
        z = g;
        g = f;
        f = e;
        e = d + t1;
        d = c;
        c = b;
        b = a;
        a = t1 + t2;
      }
      int[] v = {a, b, c, d, e, f, g, z};
      for (int i = 0; i < 8; i++)
        h[i] += v[i];
    }
    return h;
  }
  private static int crc32(byte[] data) {
    int[] table = new int[256];
    for (int i = 0; i < 256; i++) {
      int c = i;
      for (int j = 0; j < 8; j++)
        c = (c >>> 1) ^ ((c & 1) != 0 ? 0xedb88320 : 0);
      table[i] = c;
    }
    int c = 0xffffffff;
    for (byte b : data)
      c = table[(c ^ b) & 255] ^ (c >>> 8);
    return c ^ 0xffffffff;
  }
  private static int fnv1a(byte[] data) {
    int h = 0x811c9dc5;
    for (byte b : data)
      h = (h ^ (b & 255)) * 16777619;
    return h;
  }
  private static int ext(byte[] out, int o, int n) {
    while (n >= 255) {
      out[o++] = (byte)255;
      n -= 255;
    }
    out[o++] = (byte)n;
    return o;
  }
  private static int compress(byte[] data, byte[] out) {
    int n = data.length, anchor = 0, pos = 0, o = 0;
    int[] table = new int[4096];
    while (pos + 12 <= n) {
      int word = (data[pos] & 255) | ((data[pos + 1] & 255) << 8) |
                 ((data[pos + 2] & 255) << 16) | ((data[pos + 3] & 255) << 24);
      int slot = (word * 0x9e3779b1) >>> 20, previous = table[slot];
      table[slot] = pos + 1;
      if (previous == 0) {
        pos++;
        continue;
      }
      int candidate = previous - 1, offset = pos - candidate;
      if (offset > 65535 || data[candidate] != data[pos] ||
          data[candidate + 1] != data[pos + 1] ||
          data[candidate + 2] != data[pos + 2] ||
          data[candidate + 3] != data[pos + 3]) {
        pos++;
        continue;
      }
      int start = pos, len = 4;
      while (pos + len < n - 5 && data[candidate + len] == data[pos + len])
        len++;
      pos += len;
      int lit = start - anchor, extra = len - 4;
      out[o++] = (byte)((Math.min(lit, 15) << 4) | Math.min(extra, 15));
      if (lit >= 15)
        o = ext(out, o, lit - 15);
      for (int i = anchor; i < start; i++)
        out[o++] = data[i];
      out[o++] = (byte)offset;
      out[o++] = (byte)(offset >>> 8);
      if (extra >= 15)
        o = ext(out, o, extra - 15);
      anchor = pos;
    }
    int lit = n - anchor;
    out[o++] = (byte)(Math.min(lit, 15) << 4);
    if (lit >= 15)
      o = ext(out, o, lit - 15);
    for (int i = anchor; i < n; i++)
      out[o++] = data[i];
    return o;
  }
  private static int decompress(byte[] src, int n, byte[] out) {
    int p = 0, o = 0;
    while (p < n) {
      int token = src[p++] & 255, lit = token >>> 4;
      if (lit == 15) {
        int x;
        do {
          if (p == n)
            return -1;
          x = src[p++] & 255;
          lit += x;
        } while (x == 255);
      }
      if (lit > n - p || lit > out.length - o)
        return -1;
      for (int i = 0; i < lit; i++)
        out[o++] = src[p++];
      if (p == n)
        return o;
      if (n - p < 2)
        return -1;
      int off = (src[p] & 255) | ((src[p + 1] & 255) << 8);
      p += 2;
      if (off == 0 || off > o)
        return -1;
      int len = (token & 15) + 4;
      if (len == 19) {
        int x;
        do {
          if (p == n)
            return -1;
          x = src[p++] & 255;
          len += x;
        } while (x == 255);
      }
      if (len > out.length - o)
        return -1;
      for (int i = 0; i < len; i++) {
        out[o] = out[o - off];
        o++;
      }
    }
    return o;
  }
  public static void main(String[] args) throws Exception {
    if (args.length != 5 && args.length != 6)
      System.exit(2);
    byte[] data = Files.readAllBytes(Path.of(args[0]));
    int op = Integer.parseInt(args[1]), warm = Integer.parseInt(args[2]),
        samples = Integer.parseInt(args[3]);
    if (op < 0 || op > 3 || warm < 0 || samples < 1)
      System.exit(2);
    byte[] compressed = new byte[2 * data.length + 64],
           out = new byte[data.length];
    long[] times = new long[samples];
    String digest = "";
    int clen = 0;
    for (int i = 0; i < warm + samples; i++) {
      long start = System.nanoTime();
      int[] h = new int[8];
      int olen = 0;
      if (op == 0)
        h = sha256(data);
      else if (op == 1)
        h[0] = crc32(data);
      else if (op == 2)
        h[0] = fnv1a(data);
      else {
        clen = compress(data, compressed);
        olen = decompress(compressed, clen, out);
      }
      long elapsed = System.nanoTime() - start;
      if (op == 3) {
        if (olen != data.length || !Arrays.equals(data, out))
          throw new IllegalStateException("roundtrip mismatch");
      } else {
        StringBuilder d = new StringBuilder();
        for (int j = 0; j < (op == 0 ? 8 : 1); j++)
          d.append(hex(h[j]));
        digest = d.toString();
        if (!digest.equals(args[4]))
          throw new IllegalStateException("digest mismatch: " + digest);
      }
      if (i >= warm)
        times[i - warm] = elapsed;
    }
    if (op == 3 && args.length == 6)
      Files.write(Path.of(args[5]), Arrays.copyOf(compressed, clen));
    StringBuilder t = new StringBuilder();
    for (int i = 0; i < times.length; i++) {
      if (i > 0)
        t.append(',');
      t.append(times[i]);
    }
    System.out.println("{\"digest\":\"" + digest + "\",\"ns_per_step\":[" + t +
                       "]}");
  }
}
