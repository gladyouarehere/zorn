import java.util.Arrays;

public final class Ecs {
    private static final int WIDTH = 256, LANES = 4 * WIDTH, NIL = -1;
    private static final int ID = 0, X = 1, Y = 2, VELOCITY = 3, FIELDS = 4;

    private static final class Arena {
        private final int[] slots, generation;
        private int high, freeHead = NIL;

        Arena(int size) {
            slots = new int[size * FIELDS];
            generation = new int[size];
        }

        long allocate(int id) {
            int i = freeHead;
            if (i == NIL) i = high++;
            else freeHead = slots[i * FIELDS + ID];
            int p = i * FIELDS;
            slots[p + ID] = id;
            slots[p + X] = id * 3;
            slots[p + Y] = id * 5;
            slots[p + VELOCITY] = 1 + id % 31;
            return handle(i, ++generation[i]);
        }

        private boolean live(long h) {
            int i = (int) h, gen = (int) (h >>> 32);
            return i >= 0 && i < high && (gen & 1) != 0 && generation[i] == gen;
        }

        int at(long h) {
            if (!live(h)) throw new IllegalStateException("stale handle");
            return (int) h * FIELDS;
        }

        boolean release(long h) {
            if (!live(h)) return false;
            int i = (int) h;
            if (++generation[i] != -2) {
                slots[i * FIELDS + ID] = freeHead;
                freeHead = i;
            }
            return true;
        }

        static long handle(int index, int gen) {
            return ((long) gen << 32) | Integer.toUnsignedLong(index);
        }
    }

    private final Arena arena;
    private final int size;
    private final long[] current = new long[LANES], retired = new long[LANES];
    private int tick;
    private long accepted, rejected;

    private Ecs(int count) {
        size = count;
        arena = new Arena(size);
        int stride = size / LANES;
        for (int i = 0; i < size; i++) {
            long h = arena.allocate(i);
            if (i < stride * LANES && i % stride == 0) current[i / stride] = h;
        }
    }

    private void step() {
        int bucket = tick % 4 * WIDTH;
        int[] slots = arena.slots;
        if (tick != 0) {
            int previous = (bucket + 3 * WIDTH) % LANES;
            for (int i = previous; i < previous + WIDTH; i++) {
                slots[arena.at(current[i]) + VELOCITY] += 7;
                accepted++;
            }
        }
        for (int i = bucket; i < bucket + WIDTH; i++) {
            if (retired[i] != 0) {
                if (arena.release(retired[i])) throw new IllegalStateException("stale release succeeded");
                rejected++;
            }
        }
        for (int i = bucket; i < bucket + WIDTH; i++) {
            if (!arena.release(current[i])) throw new IllegalStateException("live release failed");
            retired[i] = current[i];
        }
        for (int i = 0; i < WIDTH; i++)
            current[bucket + i] = arena.allocate(size + tick * WIDTH + i);

        for (int i = 0; i < arena.high; i++) {
            int gen = arena.generation[i];
            if ((gen & 1) != 0) {
                int p = arena.at(Arena.handle(i, gen));
                slots[p + X] += slots[p + VELOCITY];
                slots[p + Y] += slots[p + X];
            }
        }
        tick++;
    }

    private static long mix(long hash, long value) {
        return (hash ^ value) * 1099511628211L;
    }

    private long checksum() {
        long hash = mix(mix(mix(0xcbf29ce484222325L, tick), accepted), rejected);
        int count = 0;
        for (int i = 0; i < arena.high; i++) {
            int gen = arena.generation[i];
            if ((gen & 1) != 0) {
                int p = arena.at(Arena.handle(i, gen));
                for (int field = 0; field < FIELDS; field++)
                    hash = mix(hash, Integer.toUnsignedLong(arena.slots[p + field]));
                count++;
            }
        }
        if (count != size) throw new IllegalStateException("incorrect live count");
        for (long h : current) hash = mix(hash, Integer.toUnsignedLong(arena.slots[arena.at(h) + ID]));
        return hash;
    }

    public static void main(String[] args) {
        if (args.length != 3) throw new IllegalArgumentException("expected ENTITIES WARMUP TICKS");
        int[] inputs = Arrays.stream(args).mapToInt(Integer::parseInt).toArray();
        Ecs world = new Ecs(inputs[0]);
        long[] frames = new long[inputs[2]];
        for (int i = 0; i < inputs[1]; i++) world.step();
        for (int i = 0; i < frames.length; i++) {
            long start = System.nanoTime();
            world.step();
            frames[i] = System.nanoTime() - start;
        }
        System.out.printf("%016x%n", world.checksum());
        for (long frame : frames) System.out.println(frame);
    }
}
