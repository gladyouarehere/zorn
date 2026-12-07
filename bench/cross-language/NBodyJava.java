import java.util.Arrays;
import nbody.NBodySystem;

public final class NBodyJava {
    private static double energy(int steps) {
        NBodySystem system = new NBodySystem();
        for (int i = 0; i < steps; i++) {
            system.advance(0.01);
        }
        return system.energy();
    }

    private static void check(double energy, double expected, double tolerance) {
        if (!(Math.abs(energy - expected) <= tolerance)) {
            throw new IllegalStateException("NBody energy " + energy + ", expected " + expected);
        }
    }

    public static void main(String[] args) {
        int steps = Integer.parseInt(args[0]);
        double expected = Double.parseDouble(args[1]);
        double tolerance = Double.parseDouble(args[2]);
        int warmup = Integer.parseInt(args[3]);
        int samples = Integer.parseInt(args[4]);
        double first = energy(steps);
        check(first, expected, tolerance);
        for (int i = 0; i < warmup; i++) {
            check(energy(steps), expected, tolerance);
        }
        double last = first;
        long[] times = new long[samples];
        for (int i = 0; i < samples; i++) {
            long start = System.nanoTime();
            last = energy(steps);
            times[i] = System.nanoTime() - start;
            check(last, expected, tolerance);
        }
        System.out.println("{\"result\":" + first + ",\"result_final\":" + last
            + ",\"ns_per_batch\":" + Arrays.toString(times) + "}");
    }
}
