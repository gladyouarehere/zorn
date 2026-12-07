import java.io.BufferedOutputStream;
import java.nio.file.Path;
import java.util.Arrays;

/** Entry point shared by the JVMs and both Native Image collectors. */
public final class GraalBench {
    private static void awfy(String[] args) throws Throwable {
        int warmup = Integer.parseInt(args[4]);
        int samples = Integer.parseInt(args[5]);
        CrossLanguageJava.prepare(args[1], true, Integer.parseInt(args[2]), Long.parseLong(args[3]));
        long[] curve = new long[warmup];
        curve[0] = CrossLanguageJava.measure();
        System.out.println("{\"result\":" + CrossLanguageJava.blackhole + ",\"first_ns\":" + curve[0] + "}");
        for (int i = 1; i < warmup; i++) curve[i] = CrossLanguageJava.measure();
        long[] steady = new long[samples];
        for (int i = 0; i < samples; i++) steady[i] = CrossLanguageJava.measure();
        System.out.println("{\"result_final\":" + CrossLanguageJava.blackhole
                           + ",\"warmup_ns\":" + Arrays.toString(curve)
                           + ",\"steady_ns\":" + Arrays.toString(steady) + "}");
    }

    private static void wordCount(Path path) throws Exception {
        var out = new BufferedOutputStream(System.out);
        while (System.in.read() != -1) {
            Count.count(path, out);
            out.write(0);
            out.flush();
        }
    }

    public static void main(String[] args) throws Throwable {
        switch (args[0]) {
            case "awfy" -> awfy(args);
            case "word-count" -> wordCount(Path.of(args[1]));
            case "http" -> JdkServer.main(Arrays.copyOfRange(args, 1, args.length));
            default -> throw new IllegalArgumentException("unknown workload: " + args[0]);
        }
    }
}
