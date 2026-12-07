import java.io.BufferedReader;
import java.io.InputStreamReader;

public class MemoryJava {
    private static byte[][] make(int count) {
        byte[][] table = new byte[count][];
        for (int i = 0; i < count; i++) {
            byte[] block = new byte[4096];
            block[0] = 1;
            block[4095] = 2;
            table[i] = block;
        }
        return table;
    }

    private static long checksum(byte[][] table) {
        long sum = 0;
        for (byte[] block : table) sum += block[0] + block[4095];
        return sum;
    }

    private static void checkpoint(String phase, byte[][] table, BufferedReader input) throws Exception {
        System.out.println("{\"phase\":\"" + phase + "\",\"checksum\":" + checksum(table) + "}");
        System.out.flush();
        if (input.readLine() == null) throw new IllegalStateException("checkpoint closed");
        java.lang.ref.Reference.reachabilityFence(table);
    }

    public static void main(String[] args) throws Exception {
        int count = Integer.parseInt(args[0]);
        int warmup = Integer.parseInt(args[1]);
        int samples = Integer.parseInt(args[2]);
        long expected = 3L * count;
        BufferedReader input = new BufferedReader(new InputStreamReader(System.in));
        byte[][] retained = make(count);
        if (checksum(retained) != expected) throw new AssertionError();
        checkpoint("retained", retained, input);
        byte[][] transientTable = make(count);
        if (checksum(transientTable) != expected) throw new AssertionError();
        checkpoint("transient", transientTable, input);
        transientTable = null;
        long[] times = new long[samples];
        for (int i = 0; i < warmup + samples; i++) {
            long start = System.nanoTime();
            transientTable = make(count);
            if (checksum(transientTable) != expected) throw new AssertionError();
            transientTable = null;
            long end = System.nanoTime();
            if (i >= warmup) times[i - warmup] = end - start;
        }
        long result = checksum(retained);
        if (result != expected) throw new AssertionError();
        StringBuilder json = new StringBuilder("{\"checksum\":" + result + ",\"cycle_ns\":[");
        for (int i = 0; i < times.length; i++) {
            if (i != 0) json.append(',');
            json.append(times[i]);
        }
        System.out.println(json.append("]}"));
        java.lang.ref.Reference.reachabilityFence(retained);
    }
}
