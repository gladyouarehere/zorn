// Java adapter and primitive ports of Are We Fast Yet? (see AWFY-LICENSE.md).
import java.lang.invoke.MethodHandle;
import java.lang.invoke.MethodHandles;
import java.lang.management.GarbageCollectorMXBean;
import java.lang.management.ManagementFactory;
import java.lang.management.RuntimeMXBean;
import java.lang.reflect.Method;
import java.util.Arrays;
import java.util.List;
import com.sun.management.HotSpotDiagnosticMXBean;
import com.sun.management.ThreadMXBean;

public final class CrossLanguageJava {
    // Eleven elements make 823,059,745 calls, the largest Permute count that fits an int.
    private static final int PERMUTE_CAPACITY = 11;
    private static volatile int inputSize;
    static volatile long blackhole;
    private static Benchmark upstream;
    private static MethodHandle mandelbrot;
    private static String name;
    private static boolean matched;
    private static long expected;

    private static long invoke() throws Throwable {
        int size = inputSize;
        if (!matched) {
            switch (name) {
                case "sieve": return (int) upstream.benchmark();
                case "queens": return (boolean) upstream.benchmark() ? 1 : 0;
                case "mandelbrot": return (int) mandelbrot.invokeExact((Mandelbrot) upstream, size);
                case "storage", "towers", "list", "permute", "bounce": return (int) upstream.benchmark();
                case "richards": return (long) upstream.benchmark();
                default: throw new IllegalArgumentException(name);
            }
        }
        switch (name) {
            case "sieve":
                boolean[] flags = new boolean[size];
                Arrays.fill(flags, true);
                return ((Sieve) upstream).sieve(flags, size);
            case "queens":
                boolean solved = true;
                for (int i = 0; i < 10; i++) solved = solved && new Board(size).solve();
                return solved ? 1 : 0;
            case "mandelbrot": return matchedMandelbrot(size);
            case "permute": return new Permuter(size).run();
            default: throw new IllegalArgumentException(name);
        }
    }

    static long measure() throws Throwable {
        long start = System.nanoTime();
        long result = invoke();
        long elapsed = System.nanoTime() - start;
        blackhole = result;
        if (result != expected) throw new IllegalStateException("expected " + expected + ", got " + result);
        return elapsed;
    }

    private static final class Board {
        final boolean[] rows, maxs, mins;
        final int[] queens;
        Board(int size) {
            rows = new boolean[size];
            maxs = new boolean[size * 2];
            mins = new boolean[size * 2];
            queens = new int[size];
            Arrays.fill(rows, true);
            Arrays.fill(maxs, true);
            Arrays.fill(mins, true);
            Arrays.fill(queens, -1);
        }
        boolean place(int column) {
            for (int row = 0; row < rows.length; row++) {
                int max = column + row, min = column + rows.length - 1 - row;
                if (rows[row] && maxs[max] && mins[min]) {
                    queens[row] = column;
                    rows[row] = maxs[max] = mins[min] = false;
                    if (column == rows.length - 1 || place(column + 1)) return true;
                    rows[row] = maxs[max] = mins[min] = true;
                }
            }
            return false;
        }
        boolean solve() {
            if (!place(0)) return false;
            int sum = 0;
            for (int queen : queens) {
                if (queen < 0) return false;
                sum += queen;
            }
            return sum == rows.length * (rows.length - 1) / 2;
        }
    }

    private static final class Permuter {
        private int count;
        private final int[] v;

        Permuter(int size) {
            v = new int[size];
            // Distinct elements make every swap move data; AWFY's zero-filled array cannot show one.
            for (int i = 0; i < size; i++) v[i] = i;
        }

        void permute(int n) {
            count++;
            if (n != 0) {
                int n1 = n - 1;
                permute(n1);
                for (int i = n1; i >= 0; i--) {
                    swap(n1, i);
                    permute(n1);
                    swap(n1, i);
                }
            }
        }

        private void swap(int i, int j) {
            int tmp = v[i];
            v[i] = v[j];
            v[j] = tmp;
        }

        int run() {
            permute(v.length);
            // Every swap is undone after its recursive call, so the array must be restored.
            for (int i = 0; i < v.length; i++) {
                if (v[i] != i) return 0;
            }
            return count;
        }
    }

    private static int matchedMandelbrot(int size) {
        int sum = 0, byteAcc = 0, bitNum = 0;
        for (int y = 0; y < size; y++) {
            double ci = 2.0 * y / size - 1.0;
            for (int x = 0; x < size; x++) {
                double zrzr = 0.0, zi = 0.0, zizi = 0.0;
                double cr = 2.0 * x / size - 1.5;
                int escape = 0;
                for (int z = 0; z < 50; z++) {
                    double zr = zrzr - zizi + cr;
                    zi = 2.0 * zr * zi + ci;
                    zrzr = zr * zr;
                    zizi = zi * zi;
                    if (zrzr + zizi > 4.0) { escape = 1; break; }
                }
                byteAcc = (byteAcc << 1) + escape;
                bitNum++;
                if (bitNum == 8 || x == size - 1) {
                    if (bitNum != 8) byteAcc <<= 8 - bitNum;
                    sum += byteAcc;
                    byteAcc = bitNum = 0;
                }
            }
        }
        return sum;
    }

    // A flat window is evidence of stability, not proof that the JVM will not recompile later.
    private static boolean stable(long[] times, int count) {
        if (count < 150 || count % 50 != 0) return false;
        long min = Long.MAX_VALUE, max = 0;
        for (int i = count - 150; i < count; i += 50) {
            long[] window = Arrays.copyOfRange(times, i, i + 50);
            Arrays.sort(window);
            long median = (window[24] + window[25]) / 2;
            min = Math.min(min, median);
            max = Math.max(max, median);
        }
        return max <= min * 1.10;
    }

    private static String quote(String value) {
        StringBuilder text = new StringBuilder("\"");
        for (int i = 0; i < value.length(); i++) {
            char c = value.charAt(i);
            if (c == '"' || c == '\\') text.append('\\').append(c);
            else if (c < 32) text.append(String.format("\\u%04x", (int) c));
            else text.append(c);
        }
        return text.append('"').toString();
    }

    static void prepare(String workload, boolean useMatched, int size, long oracle) throws Throwable {
        name = workload;
        matched = useMatched;
        inputSize = size;
        expected = oracle;
        if (inputSize <= 0 ||
            (!matched && ((name.equals("sieve") && inputSize != 5000) ||
                          (name.equals("queens") && inputSize != 8) ||
                          (name.equals("towers") && inputSize != 13) ||
                          (name.equals("bounce") && inputSize != 100) ||
                          (name.equals("list") && inputSize != 15) ||
                          (name.equals("permute") && inputSize != 6))) ||
            (name.equals("permute") && inputSize > PERMUTE_CAPACITY)) {
            throw new IllegalArgumentException("invalid size or iteration count");
        }
        switch (name) {
            case "sieve": upstream = new Sieve(); break;
            case "queens": upstream = new Queens(); break;
            case "mandelbrot":
                upstream = new Mandelbrot();
                if (!matched) {
                    Method method = Mandelbrot.class.getDeclaredMethod("mandelbrot", int.class);
                    method.setAccessible(true);
                    mandelbrot = MethodHandles.lookup().unreflect(method);
                }
                break;
            case "storage": upstream = (Benchmark) Class.forName("Storage").getConstructor().newInstance(); break;
            case "towers": upstream = (Benchmark) Class.forName("Towers").getConstructor().newInstance(); break;
            case "bounce": upstream = (Benchmark) Class.forName("Bounce").getConstructor().newInstance(); break;
            case "list": upstream = (Benchmark) Class.forName("List").getConstructor().newInstance(); break;
            case "permute": upstream = (Benchmark) Class.forName("Permute").getConstructor().newInstance(); break;
            case "richards": upstream = (Benchmark) Class.forName("Richards").getConstructor().newInstance(); break;
            default: throw new IllegalArgumentException(name);
        }
    }

    public static void main(String[] args) throws Throwable {
        int maxWarmup = Integer.parseInt(args[4]);
        int samples = Integer.parseInt(args[5]);
        if (maxWarmup <= 0 || samples <= 0) {
            throw new IllegalArgumentException("invalid iteration count");
        }
        prepare(args[0], args[1].equals("matched"), Integer.parseInt(args[2]), Long.parseLong(args[3]));

        long first = measure();
        System.out.println("{\"result\":" + blackhole + ",\"first_ns\":" + first + "}");
        List<GarbageCollectorMXBean> collectors = ManagementFactory.getGarbageCollectorMXBeans();
        long[] gcCounts = new long[collectors.size()], gcTimes = new long[collectors.size()];
        for (int i = 0; i < collectors.size(); i++) {
            gcCounts[i] = collectors.get(i).getCollectionCount();
            gcTimes[i] = collectors.get(i).getCollectionTime();
        }
        ThreadMXBean threads = (ThreadMXBean) ManagementFactory.getThreadMXBean();
        boolean hasAllocation = threads.isThreadAllocatedMemorySupported() && threads.isThreadAllocatedMemoryEnabled();
        long thread = Thread.currentThread().getId();
        long allocated = hasAllocation ? threads.getThreadAllocatedBytes(thread) : -1;

        long[] warmup = new long[maxWarmup];
        warmup[0] = first;
        int count = 1;
        boolean reached = false;
        while (count < maxWarmup && !reached) {
            warmup[count++] = measure();
            reached = stable(warmup, count);
        }
        long[] timings = new long[samples];
        for (int i = 0; i < samples; i++) timings[i] = measure();
        long allocatedEnd = hasAllocation ? threads.getThreadAllocatedBytes(thread) : -1;

        RuntimeMXBean vm = ManagementFactory.getRuntimeMXBean();
        HotSpotDiagnosticMXBean flags = ManagementFactory.getPlatformMXBean(HotSpotDiagnosticMXBean.class);
        StringBuilder json = new StringBuilder("{\"result_final\":").append(blackhole)
            .append(",\"warmup_ns\":").append(Arrays.toString(Arrays.copyOf(warmup, count)))
            .append(",\"warmup_stable\":").append(reached)
            .append(",\"steady_ns\":").append(Arrays.toString(timings))
            .append(",\"allocated_bytes\":").append(hasAllocation ? Long.toString(allocatedEnd - allocated) : "null")
            .append(",\"vm_name\":").append(quote(vm.getVmName()))
            .append(",\"vm_version\":").append(quote(vm.getVmVersion()))
            .append(",\"tiered_compilation\":").append(flags.getVMOption("TieredCompilation").getValue())
            .append(",\"tiered_stop_at_level\":").append(flags.getVMOption("TieredStopAtLevel").getValue())
            .append(",\"input_arguments\":[");
        for (int i = 0; i < vm.getInputArguments().size(); i++) {
            if (i > 0) json.append(',');
            json.append(quote(vm.getInputArguments().get(i)));
        }
        json.append("],\"gc\":[");
        for (int i = 0; i < collectors.size(); i++) {
            if (i > 0) json.append(',');
            GarbageCollectorMXBean gc = collectors.get(i);
            long afterCount = gc.getCollectionCount(), afterTime = gc.getCollectionTime();
            json.append("{\"name\":").append(quote(gc.getName()))
                .append(",\"collections\":").append(gcCounts[i] < 0 || afterCount < 0 ? "null" : afterCount - gcCounts[i])
                .append(",\"collection_ms\":").append(gcTimes[i] < 0 || afterTime < 0 ? "null" : afterTime - gcTimes[i])
                .append('}');
        }
        System.out.println(json.append("]}"));
    }
}
