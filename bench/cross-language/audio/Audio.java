import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.file.Files;
import java.nio.file.Path;

public final class Audio {
    private static final int SAMPLES = 256;
    private final int[] carrier = new int[16], modulator = new int[16];
    private final int[] z1 = new int[4], z2 = new int[4];
    private final int[][] history = new int[2][64];
    private final int[] taps = new int[64];
    private final short[] pcm = new short[SAMPLES];
    private int head;

    private Audio() {
        for (int i = 0; i < 32; i++) taps[63 - i] = taps[i] = 2 * (i + 1);
    }

    private static int triangle(int phase) {
        return phase < 32768 ? phase - 16384 : 49151 - phase;
    }

    private int biquad(int slot, int x, int b0, int feedback1, int feedback2) {
        int y = (b0 * x + z1[slot]) >> 12;
        z1[slot] = (2 * b0) * x + feedback1 * y + z2[slot];
        z2[slot] = b0 * x - feedback2 * y;
        return y;
    }

    private short filter(int channel, int input) {
        int first = biquad(channel, input, 320, 4352, 1536);
        int[] delay = history[channel];
        delay[head] = biquad(channel + 2, first, 512, 3328, 1280);
        int sum = 0;
        for (int tap = 0; tap < 64; tap++) sum += delay[(head + 64 - tap) & 63] * taps[tap];
        return (short) Math.min(32767, Math.max(-32768, sum >> 11));
    }

    private void step() {
        for (int frame = 0; frame < SAMPLES / 2; frame++) {
            int left = 0, right = 0;
            for (int v = 0; v < 16; v++) {
                int mod = (modulator[v] + 61 + 13 * v) & 65535;
                int phase = (carrier[v] + 151 + 29 * v + (triangle(mod) >> 10)) & 65535;
                modulator[v] = mod;
                carrier[v] = phase;
                int wave = (3 * triangle(phase) + phase - 32768) >> 2;
                left += wave * (16 - v);
                right += wave * (v + 1);
            }
            pcm[2 * frame] = filter(0, left >> 7);
            pcm[2 * frame + 1] = filter(1, right >> 7);
            head = (head + 1) & 63;
        }
    }

    public static void main(String[] args) throws Exception {
        int warmup = Integer.parseInt(args[0]), buffers = Integer.parseInt(args[1]);
        Audio synth = new Audio();
        long[] ns = new long[buffers];
        short[] pcm = new short[buffers * SAMPLES];
        for (int i = 0; i < warmup; i++) synth.step();
        long start = System.nanoTime();
        for (int i = 0; i < buffers; i++) {
            long begin = System.nanoTime();
            synth.step();
            ns[i] = System.nanoTime() - begin;
            System.arraycopy(synth.pcm, 0, pcm, i * SAMPLES, SAMPLES);
        }
        long elapsed = System.nanoTime() - start;
        ByteBuffer output = ByteBuffer.allocate(2 * pcm.length).order(ByteOrder.LITTLE_ENDIAN);
        output.asShortBuffer().put(pcm);
        Files.write(Path.of(args[2]), output.array());
        StringBuilder timings = new StringBuilder().append(elapsed).append('\n');
        for (long duration : ns) timings.append(duration).append('\n');
        System.out.print(timings);
    }
}
