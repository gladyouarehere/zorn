// Adapter for the unmodified AWFY Java CD collision detector (see AWFY-LICENSE.md).
import java.lang.invoke.MethodHandle;
import java.lang.invoke.MethodHandles;
import java.lang.reflect.Method;
import java.util.Arrays;

public final class CDJava {
    // Upstream's public innerBenchmarkLoop returns only whether the private count verified.
    private static final MethodHandle BENCHMARK;
    static {
        try {
            Method method = CD.class.getDeclaredMethod("benchmark", int.class);
            method.setAccessible(true);
            BENCHMARK = MethodHandles.lookup().unreflect(method);
        } catch (ReflectiveOperationException e) {
            throw new ExceptionInInitializerError(e);
        }
    }

    private static int kernel(CD benchmark, int aircraft) throws Throwable {
        int collisions = (int) BENCHMARK.invokeExact(benchmark, aircraft);
        if (!benchmark.verifyResult(collisions, aircraft)) {
            throw new IllegalStateException("CD oracle mismatch: " + collisions);
        }
        return collisions;
    }

    public static void main(String[] args) throws Throwable {
        if (args.length != 3) throw new IllegalArgumentException("warmup samples aircraft");
        int warmup = Integer.parseInt(args[0]), samples = Integer.parseInt(args[1]);
        int aircraft = Integer.parseInt(args[2]);
        if (warmup < 0 || samples < 1 || aircraft < 1) throw new IllegalArgumentException("invalid iteration count or size");
        CD benchmark = new CD();
        int first = kernel(benchmark, aircraft);
        for (int i = 0; i < warmup; i++) kernel(benchmark, aircraft);
        long[] times = new long[samples];
        int last = 0;
        for (int i = 0; i < samples; i++) {
            long start = System.nanoTime();
            last = kernel(benchmark, aircraft);
            times[i] = System.nanoTime() - start;
        }
        System.out.println("{\"result\":" + first + ",\"result_final\":" + last +
            ",\"ns_per_step\":" + Arrays.toString(times) + "}");
    }
}
