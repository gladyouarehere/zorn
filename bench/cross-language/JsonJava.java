// Adapter for the unmodified AWFY Java Json parser (see AWFY-LICENSE.md).
import java.lang.reflect.Field;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Arrays;
import json.JsonValue;

public final class JsonJava {
    private static volatile Object sink;
    private static int kernel(Json benchmark) {
        JsonValue root = (JsonValue) benchmark.benchmark();
        if (!benchmark.verifyResult(root)) throw new IllegalStateException("Json oracle mismatch");
        JsonValue head = root.asObject().get("head");
        if (!head.asObject().get("requestCounter").toString().equals("4")) {
            throw new IllegalStateException("bad request counter");
        }
        JsonValue first = root.asObject().get("operations").asArray().get(0);
        if (!first.isArray() || first.asArray().size() != 2 ||
            !first.asArray().get(0).isString() || !first.asArray().get(1).isString()) {
            throw new IllegalStateException("bad first operation");
        }
        sink = root;
        sink = null;
        return 156;
    }
    public static void main(String[] args) throws Exception {
        if (args.length != 3) throw new IllegalArgumentException("fixture warmup samples");
        String input = Files.readString(Path.of(args[0]), StandardCharsets.UTF_8);
        Field fixture = Json.class.getDeclaredField("rapBenchmarkMinified");
        fixture.setAccessible(true);
        if (!input.equals(fixture.get(null))) throw new IllegalStateException("upstream fixture mismatch");
        int warmup = Integer.parseInt(args[1]), samples = Integer.parseInt(args[2]);
        if (warmup < 0 || samples < 1) throw new IllegalArgumentException("invalid iteration count");
        Json benchmark = new Json();
        int first = kernel(benchmark);
        for (int i = 0; i < warmup; i++) kernel(benchmark);
        long[] times = new long[samples];
        int last = 0;
        for (int i = 0; i < samples; i++) {
            long start = System.nanoTime();
            last = kernel(benchmark);
            times[i] = System.nanoTime() - start;
        }
        System.out.println("{\"result\":" + first + ",\"result_final\":" + last +
            ",\"ns_per_step\":" + Arrays.toString(times) + "}");
    }
}
