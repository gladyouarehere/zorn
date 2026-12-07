// Matched single-threaded Benchmarks Game kernels and timing adapter.
public final class BenchGameJava {
    static long fannkuch(int n) {
        int[] perm = new int[n], work = new int[n], count = new int[n];
        for (int i = 0; i < n; ++i) perm[i] = i;
        int r = n, maximum = 0, sum = 0;
        boolean positive = true;
        for (;;) {
            while (r > 1) { count[r - 1] = r; --r; }
            System.arraycopy(perm, 0, work, 0, n);
            int flips = 0;
            while (work[0] != 0) {
                for (int l = 0, h = work[0]; l < h; ++l, --h) {
                    int t = work[l]; work[l] = work[h]; work[h] = t;
                }
                ++flips;
            }
            maximum = Math.max(maximum, flips);
            sum += positive ? flips : -flips;
            for (;;) {
                if (r == n) return (long)(sum + 1) * 128 + maximum;
                int first = perm[0];
                for (int i = 0; i < r; ++i) perm[i] = perm[i+1];
                perm[r] = first;
                if (--count[r] != 0) break;
                ++r;
            }
            positive = !positive;
        }
    }
    static void product(double[] src, double[] dst, boolean transpose) {
        int n = src.length;
        for (int i = 0; i < n; ++i) {
            double sum = 0;
            for (int j = 0; j < n; ++j) {
                int k = i+j, d = k*(k+1)/2 + (transpose ? j : i) + 1;
                sum += src[j] / (double)d;
            }
            dst[i] = sum;
        }
    }
    static long spectral(int n) {
        double[] u = new double[n], v = new double[n], tmp = new double[n];
        java.util.Arrays.fill(u, 1.0);
        for (int i = 0; i < 10; ++i) {
            product(u,tmp,false); product(tmp,v,true); product(v,tmp,false); product(tmp,u,true);
        }
        double uv = 0, vv = 0;
        for (int i = 0; i < n; ++i) { uv += u[i]*v[i]; vv += v[i]*v[i]; }
        return (long)(Math.sqrt(uv/vv)*1e9 + 0.5);
    }
    public static void main(String[] args) {
        if (args.length != 5) throw new IllegalArgumentException("WORKLOAD SIZE EXPECTED WARMUP SAMPLES");
        String name = args[0];
        int n = Integer.parseInt(args[1]), warmup = Integer.parseInt(args[3]), samples = Integer.parseInt(args[4]);
        long expected = Long.parseLong(args[2]);
        if (!(name.equals("fannkuch") && n >= 1 && n <= 12) &&
            !(name.equals("spectral") && n >= 1 && n <= 5500)) throw new IllegalArgumentException("invalid workload/size");
        if (warmup < 0 || samples < 1) throw new IllegalArgumentException("invalid counts");
        StringBuilder times = new StringBuilder();
        long result = 0;
        for (int i = -warmup; i < samples; ++i) {
            long start = System.nanoTime();
            result = name.equals("fannkuch") ? fannkuch(n) : spectral(n);
            long elapsed = System.nanoTime() - start;
            if (result != expected) throw new AssertionError("oracle mismatch: got " + result + " expected " + expected);
            if (i >= 0) { if (i > 0) times.append(','); times.append(elapsed); }
        }
        System.out.println("{\"result\":" + result + ",\"ns_per_step\":[" + times + "]}");
    }
}
