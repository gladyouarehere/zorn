// Columnar query benchmark: Java port. See README.md for the contract.
// usage: java ColumnarJava ROWS MODE WARMUP ITERATIONS   (MODE 0 filter, 1 aggregate, 2 join)
// Every column value is below 2^31, so int[] holds the u32 columns exactly; u32
// arithmetic wraps in int and is read back with Integer.toUnsignedLong.
import java.util.Arrays;

public final class ColumnarJava {
    static final int GROUPS = 65536;
    static final int KEY_MULTIPLIER = 0x2545F491;
    static final int HASH_MULTIPLIER = 0x9E3779B1;
    static final int FNV_BASIS = (int) 2166136261L;
    static final int FNV_PRIME = 16777619;
    static final String USAGE = "usage: columnar ROWS MODE WARMUP ITERATIONS";

    static final class Table {
        int n, m;
        int[] cust, grp, quantity, price, discount, date, dkey, region;

        int revenue(int i) {
            return price[i] * (100 - discount[i]);
        }
    }

    /** Growable int vector: starts empty, doubles from 16 entries. */
    static final class Vec {
        int[] data = new int[0];
        int len;

        void push(int x) {
            if (len == data.length)
                data = Arrays.copyOf(data, len == 0 ? 16 : len * 2);
            data[len++] = x;
        }
    }

    record Result(long count, long total, int digest) {}

    static void fail(String what) {
        System.err.println("columnar: " + what);
        System.exit(2);
    }

    static int fold(int h, int v) {
        return (h ^ v) * FNV_PRIME;
    }

    static int bitsFor(int cap) {
        int bits = 0;
        while ((1 << bits) < cap)
            bits++;
        return bits;
    }

    static int capacity(int entries) {
        int cap = 1;
        while (cap < 2 * entries)
            cap *= 2;
        return cap;
    }

    static int slotOf(int key, int bits) {
        return bits != 0 ? (key * HASH_MULTIPLIER) >>> (32 - bits) : 0;
    }

    static int x = (int) 2463534242L;

    /** Next draw, reduced modulo d as an unsigned 32-bit value. */
    static int next(int d) {
        x ^= x << 13;
        x ^= x >>> 17;
        x ^= x << 5;
        return Integer.remainderUnsigned(x, d);
    }

    static Table generate(int n) {
        Table t = new Table();
        t.n = n;
        t.m = Math.max(1, n / 8);
        t.cust = new int[n];
        t.grp = new int[n];
        t.quantity = new int[n];
        t.price = new int[n];
        t.discount = new int[n];
        t.date = new int[n];
        t.dkey = new int[t.m];
        t.region = new int[t.m];
        int domain = t.m + t.m / 4;
        for (int j = 0; j < t.m; j++) {
            t.dkey[j] = (j * KEY_MULTIPLIER) & 0x7FFFFFFF;
            t.region[j] = next(25);
        }
        for (int i = 0; i < n; i++) {
            t.cust[i] = (next(domain) * KEY_MULTIPLIER) & 0x7FFFFFFF;
            t.grp[i] = next(GROUPS) * 7919 + 1;
            t.quantity[i] = next(50) + 1;
            t.price[i] = next(100000) + 100;
            t.discount[i] = next(11);
            t.date[i] = next(2557);
        }
        return t;
    }

    static Result filter(Table t) {
        Vec sel = new Vec();
        int[] date = t.date, discount = t.discount, quantity = t.quantity;
        for (int i = 0; i < t.n; i++)
            if (date[i] >= 365 && date[i] < 1460 && discount[i] >= 2 && discount[i] <= 8 && quantity[i] < 30)
                sel.push(i);
        long total = 0;
        int digest = 0;
        for (int k = 0; k < sel.len; k++) {
            int i = sel.data[k], rev = t.revenue(i);
            total += rev;
            digest += fold(fold(FNV_BASIS, i), rev);
        }
        return new Result(sel.len, total, digest);
    }

    static Result aggregate(Table t) {
        int cap = capacity(Math.min(t.n, GROUPS)), bits = bitsFor(cap), mask = cap - 1;
        int[] slots = new int[cap];
        Vec key = new Vec(), count = new Vec(), qty = new Vec(), low = new Vec(), high = new Vec();
        long[] sum = new long[0];
        int[] grp = t.grp, quantity = t.quantity, price = t.price;
        for (int i = 0; i < t.n; i++) {
            int k = grp[i], s = slotOf(k, bits), g;
            while ((g = slots[s]) != 0 && key.data[g - 1] != k)
                s = (s + 1) & mask;
            int rev = t.revenue(i), p = price[i];
            if (g == 0) {
                slots[s] = key.len + 1;
                key.push(k);
                count.push(1);
                qty.push(quantity[i]);
                low.push(p);
                high.push(p);
                if (sum.length == key.len - 1)
                    sum = Arrays.copyOf(sum, sum.length == 0 ? 16 : sum.length * 2);
                sum[key.len - 1] = rev;
            } else {
                g--;
                count.data[g]++;
                qty.data[g] += quantity[i];
                sum[g] += rev;
                if (p < low.data[g])
                    low.data[g] = p;
                if (p > high.data[g])
                    high.data[g] = p;
            }
        }
        long total = 0;
        int digest = 0;
        for (int g = 0; g < key.len; g++) {
            int h = fold(fold(fold(FNV_BASIS, key.data[g]), count.data[g]), qty.data[g]);
            h = fold(fold(h, (int) sum[g]), (int) (sum[g] >>> 32));
            digest += fold(fold(h, low.data[g]), high.data[g]);
            total += sum[g];
        }
        return new Result(key.len, total, digest);
    }

    static Result join(Table t) {
        int cap = capacity(t.m), bits = bitsFor(cap), mask = cap - 1;
        int[] slots = new int[cap];
        int[] dkey = t.dkey, cust = t.cust, region = t.region;
        for (int j = 0; j < t.m; j++) {
            int s = slotOf(dkey[j], bits);
            while (slots[s] != 0)
                s = (s + 1) & mask;
            slots[s] = j + 1;
        }
        Vec left = new Vec(), right = new Vec();
        for (int i = 0; i < t.n; i++) {
            int k = cust[i], s = slotOf(k, bits), e;
            while ((e = slots[s]) != 0) {
                if (dkey[e - 1] == k) {
                    left.push(i);
                    right.push(e - 1);
                    break;
                }
                s = (s + 1) & mask;
            }
        }
        long total = 0;
        int digest = 0;
        for (int k = 0; k < left.len; k++) {
            int i = left.data[k], j = right.data[k], r = region[j];
            total += (long) t.revenue(i) * (r + 1);
            digest += fold(fold(fold(FNV_BASIS, i), j), r);
        }
        return new Result(left.len, total, digest);
    }

    static int arg(String s, int max) {
        long v = 0;
        for (int k = 0; k < s.length(); k++) {
            char c = s.charAt(k);
            if (c < '0' || c > '9' || (v = v * 10 + (c - '0')) > max)
                fail(USAGE);
        }
        if (s.isEmpty())
            fail(USAGE);
        return (int) v;
    }

    static Result run(int mode, Table t) {
        return switch (mode) {
            case 0 -> filter(t);
            case 1 -> aggregate(t);
            default -> join(t);
        };
    }

    public static void main(String[] args) {
        if (args.length != 4)
            fail(USAGE);
        int n = arg(args[0], 1 << 24), mode = arg(args[1], 2), warmup = arg(args[2], 1000),
                iterations = arg(args[3], 1000);
        if (n == 0)
            fail("ROWS must be positive");
        String[] names = {"filter", "aggregate", "join"};
        long start = System.nanoTime();
        Table t = generate(n);
        long generateNs = System.nanoTime() - start;
        Result[] results = new Result[iterations];
        long[] elapsed = new long[iterations];
        for (int k = 0; k < warmup; k++)
            run(mode, t);
        for (int k = 0; k < iterations; k++) {
            start = System.nanoTime();
            results[k] = run(mode, t);
            elapsed[k] = System.nanoTime() - start;
        }
        StringBuilder out = new StringBuilder();
        out.append("{\"rows\":").append(n).append(",\"mode\":\"").append(names[mode]).append("\",\"generate_ns\":")
                .append(generateNs);
        String[] fields = {"elapsed_ns", "counts", "totals", "digests"};
        for (int f = 0; f < 4; f++) {
            out.append(",\"").append(fields[f]).append("\":[");
            for (int k = 0; k < iterations; k++) {
                if (k > 0)
                    out.append(',');
                Result r = results[k];
                switch (f) {
                    case 0 -> out.append(elapsed[k]);
                    case 1 -> out.append(r.count());
                    case 2 -> out.append(r.total());
                    default -> out.append(Integer.toUnsignedString(r.digest()));
                }
            }
            out.append(']');
        }
        out.append('}');
        System.out.println(out);
    }
}
