import java.lang.instrument.Instrumentation;

public final class SwapAgent {
    static Instrumentation instrumentation;
    public static void premain(String args, Instrumentation inst) { instrumentation = inst; }
}
