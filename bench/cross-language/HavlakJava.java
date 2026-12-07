// Drives the unmodified upstream AWFY Java Havlak benchmark (havlak/*.java,
// Copyright 2011 Google Inc., Apache-2.0; see AWFY-LICENSE.md).
//
// Timed mode:   java -cp CLASSES HavlakJava INNER WARMUP SAMPLES
// Profile mode: java -XX:-UseTLAB -cp CLASSES HavlakJava --profile INNER WARMUP SAMPLES
// Profile mode counts jdk.ObjectAllocationOutsideTLAB events, one per object
// once TLABs are disabled, in a separate untimed process.
import com.sun.management.HotSpotDiagnosticMXBean;
import java.lang.management.GarbageCollectorMXBean;
import java.lang.management.ManagementFactory;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import jdk.jfr.Recording;
import jdk.jfr.consumer.RecordedEvent;
import jdk.jfr.consumer.RecordingFile;

public final class HavlakJava {
    private static final int EXPECTED_NODES = 5213;

    // Upstream Havlak.verifyResult, kept here because the upstream version
    // writes to stdout for an unknown INNER value.
    private static int expectedLoops(int inner) {
        return switch (inner) {
            case 15000 -> 46602;
            case 1500 -> 6102;
            case 150 -> 2052;
            case 15 -> 1647;
            case 1 -> 1605;
            default -> throw new IllegalArgumentException("no oracle result for INNER " + inner);
        };
    }

    private static long packChecked(int[] r, int inner) {
        if (r.length != 2 || r[0] != expectedLoops(inner) || r[1] != EXPECTED_NODES) {
            throw new IllegalStateException("Havlak oracle mismatch: " + java.util.Arrays.toString(r));
        }
        return (long) r[0] * 4294967296L + r[1];
    }

    private static int parseCount(String text) {
        if (!text.matches("[0-9]+")) throw new IllegalArgumentException("not a decimal integer: " + text);
        return Integer.parseInt(text);
    }

    private static long gcCount(List<GarbageCollectorMXBean> beans) {
        long sum = 0;
        for (GarbageCollectorMXBean bean : beans) sum += Math.max(0, bean.getCollectionCount());
        return sum;
    }

    private static long gcTimeMs(List<GarbageCollectorMXBean> beans) {
        long sum = 0;
        for (GarbageCollectorMXBean bean : beans) sum += Math.max(0, bean.getCollectionTime());
        return sum;
    }

    private static String join(List<?> values) {
        StringBuilder out = new StringBuilder("[");
        for (int i = 0; i < values.size(); i++) out.append(i == 0 ? "" : ", ").append(values.get(i));
        return out.append(']').toString();
    }

    private static void timed(int inner, int warmup, int samples) {
        var memory = (com.sun.management.ThreadMXBean) ManagementFactory.getThreadMXBean();
        if (!memory.isThreadAllocatedMemorySupported()) throw new IllegalStateException("thread allocated bytes unavailable");
        memory.setThreadAllocatedMemoryEnabled(true);
        List<GarbageCollectorMXBean> gcs = ManagementFactory.getGarbageCollectorMXBeans();
        long thread = Thread.currentThread().threadId();
        List<Long> times = new ArrayList<>();
        List<String> allocations = new ArrayList<>();
        long first = 0, last = 0;
        for (int i = 0; i < warmup + samples; i++) {
            long bytesBefore = memory.getThreadAllocatedBytes(thread);
            long countBefore = gcCount(gcs), timeBefore = gcTimeMs(gcs);
            long start = System.nanoTime();
            int[] r = new havlak.LoopTesterApp().main(inner, 50, 10, 10, 5);
            long ns = System.nanoTime() - start;
            long bytesAfter = memory.getThreadAllocatedBytes(thread);
            long countAfter = gcCount(gcs), timeAfter = gcTimeMs(gcs);
            last = packChecked(r, inner);
            if (i == 0) first = last;
            if (i < warmup) continue;
            if (bytesBefore < 0 || bytesAfter < 0) throw new IllegalStateException("thread allocated bytes unavailable");
            times.add(ns);
            allocations.add("{\"thread_allocated_bytes\": " + (bytesAfter - bytesBefore) + ", \"gc_count\": " +
                (countAfter - countBefore) + ", \"gc_time_ms\": " + (timeAfter - timeBefore) + "}");
        }
        System.out.println("{\"result\": " + first + ", \"result_final\": " + last + ", \"ns_per_step\": " +
            join(times) + ", \"allocations\": " + join(allocations) + "}");
    }

    private static void profile(int inner, int warmup, int samples) throws Exception {
        if (Boolean.parseBoolean(ManagementFactory.getPlatformMXBean(HotSpotDiagnosticMXBean.class)
                .getVMOption("UseTLAB").getValue())) {
            throw new IllegalStateException("allocation profiling requires -XX:-UseTLAB");
        }
        long thread = Thread.currentThread().threadId();
        long first = 0, last = 0;
        for (int i = 0; i < warmup; i++) {
            last = packChecked(new havlak.LoopTesterApp().main(inner, 50, 10, 10, 5), inner);
            if (i == 0) first = last;
        }
        List<Long> objects = new ArrayList<>(), bytes = new ArrayList<>();
        for (int i = 0; i < samples; i++) {
            long started = System.nanoTime();
            Path file = Files.createTempFile(Path.of(System.getProperty("java.io.tmpdir")), "havlak-alloc-", ".jfr");
            try {
                int[] r;
                try (Recording recording = new Recording()) {
                    recording.setToDisk(true);
                    recording.enable("jdk.ObjectAllocationOutsideTLAB").withoutStackTrace();
                    recording.enable("jdk.DataLoss");
                    recording.start();
                    r = new havlak.LoopTesterApp().main(inner, 50, 10, 10, 5);
                    recording.stop();
                    recording.dump(file);
                }
                last = packChecked(r, inner);
                if (warmup == 0 && i == 0) first = last;
                long count = 0, size = 0, lost = 0;
                try (RecordingFile events = new RecordingFile(file)) {
                    while (events.hasMoreEvents()) {
                        RecordedEvent event = events.readEvent();
                        String name = event.getEventType().getName();
                        if (name.equals("jdk.DataLoss")) {
                            lost++;
                        } else if (name.equals("jdk.ObjectAllocationOutsideTLAB") && event.getThread() != null &&
                                   event.getThread().getJavaThreadId() == thread) {
                            count++;
                            size += event.getLong("allocationSize");
                        }
                    }
                }
                long recordingBytes = Files.size(file);
                if (lost != 0) throw new IllegalStateException("JFR reported " + lost + " jdk.DataLoss events");
                if (count <= 0) throw new IllegalStateException("no allocation events recorded");
                objects.add(count);
                bytes.add(size);
                System.err.printf("havlak-java profile sample %d: objects %d, bytes %d, jfr_file_bytes %d, ms %d%n",
                    i, count, size, recordingBytes, (System.nanoTime() - started) / 1_000_000);
            } finally {
                Files.deleteIfExists(file);
            }
        }
        System.out.println("{\"result\": " + first + ", \"result_final\": " + last + ", \"allocation_objects\": " +
            join(objects) + ", \"allocation_bytes\": " + join(bytes) + "}");
    }

    public static void main(String[] args) {
        try {
            boolean profile = args.length > 0 && args[0].equals("--profile");
            int offset = profile ? 1 : 0;
            if (args.length != offset + 3) {
                throw new IllegalArgumentException("usage: HavlakJava [--profile] INNER WARMUP SAMPLES");
            }
            int inner = parseCount(args[offset]), warmup = parseCount(args[offset + 1]);
            int samples = parseCount(args[offset + 2]);
            if (samples < 1) throw new IllegalArgumentException("SAMPLES must be at least 1");
            expectedLoops(inner);
            if (profile) profile(inner, warmup, samples);
            else timed(inner, warmup, samples);
            System.out.flush();
            if (System.out.checkError()) System.exit(1);
        } catch (Exception e) {
            System.err.println("HavlakJava: " + e);
            System.exit(1);
        }
    }
}
