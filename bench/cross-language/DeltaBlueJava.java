// Java adapter for the pinned AWFY DeltaBlue implementation (see AWFY-LICENSE.md).
import java.lang.management.GarbageCollectorMXBean;
import java.lang.management.ManagementFactory;
import java.lang.management.RuntimeMXBean;
import java.util.Arrays;
import java.util.List;
import com.sun.management.HotSpotDiagnosticMXBean;
import com.sun.management.ThreadMXBean;

public final class DeltaBlueJava {
    private static volatile int inputSize;
    private static volatile long blackhole;
    private static long expected;

    private static long measure() {
        long start = System.nanoTime();
        long result = DeltaBlue.runVerified(inputSize);
        long elapsed = System.nanoTime() - start;
        blackhole = result;
        if (result != expected) {
            throw new IllegalStateException("expected " + expected + ", got " + result);
        }
        return elapsed;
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

    public static void main(String[] args) {
        inputSize = Integer.parseInt(args[0]);
        expected = Long.parseLong(args[1]);
        int maxWarmup = Integer.parseInt(args[2]);
        int samples = Integer.parseInt(args[3]);
        if (inputSize <= 0 || maxWarmup <= 0 || samples <= 0) {
            throw new IllegalArgumentException("invalid size or iteration count");
        }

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
        long thread = Thread.currentThread().threadId();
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
