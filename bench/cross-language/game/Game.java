import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Arrays;

public final class Game {
    static final class Board {
        long cur, opp, mask;
        Board(long c, long o, long m) {
            cur = c;
            opp = o;
            mask = m;
        }
    }
    static final class Result {
        long nodes, elapsed;
        int best;
        int[] scores = new int[7], visits = new int[7], points = new int[7];
    }
    static long move(long mask, int c) {
        int shift = c * 7;
        return (mask + (1L << shift)) & (63L << shift);
    }
    static boolean won(long b) {
        for (int s : new int[] {1, 7, 6, 8}) {
            long m = b & (b >>> s);
            if ((m & (m >>> (2 * s))) != 0)
                return true;
        }
        return false;
    }
    static Board play(Board b, long bit) { return new Board(b.opp, b.cur | bit, b.mask | bit); }
    static Board initial(int f) {
        int[][] fixtures = {{3, 2, 3, 2, 4, 1, 4, 1}, {3, 3, 2, 4, 2, 4}};
        Board b = new Board(0, 0, 0);
        for (int c : fixtures[f])
            b = play(b, move(b.mask, c));
        return b;
    }
    static int search(Board b, int d, int alpha, int beta, Result out) {
        out.nodes++;
        if (d == 0)
            return 0;
        int best = -9999;
        for (int c = 0; c < 7; c++) {
            long bit = move(b.mask, c);
            if (bit == 0)
                continue;
            int v = won(b.cur | bit) ? 100 + d : -search(play(b, bit), d - 1, -beta, -alpha, out);
            best = Math.max(best, v);
            alpha = Math.max(alpha, v);
            if (alpha >= beta)
                break;
        }
        return best == -9999 ? 0 : best;
    }
    static void alphaBeta(int depth, int fixture, Result out) {
        Board b = initial(fixture);
        out.nodes = 1;
        int best = -10000;
        for (int c = 0; c < 7; c++) {
            long bit = move(b.mask, c);
            int v = bit == 0           ? -9999
                    : won(b.cur | bit) ? 100 + depth
                                       : -search(play(b, bit), depth - 1, -10000, 10000, out);
            out.scores[c] = v;
            if (v > best) {
                best = v;
                out.best = c;
            }
        }
    }
    static final class Node {
        Board b;
        int parent, visits, points, depth, terminal;
        int[] child = new int[7];
        Node(Board b, int p, int d, int t) {
            this.b = b;
            parent = p;
            depth = d;
            terminal = t;
        }
    }
    static boolean hasMove(long mask) {
        for (int c = 0; c < 7; c++)
            if (move(mask, c) != 0)
                return true;
        return false;
    }
    static int next(int seed) { return seed * 1664525 + 1013904223; }
    static void mcts(int iterations, int fixture, Result out) {
        ArrayList<Node> tree = new ArrayList<>(iterations + 1);
        tree.add(new Node(initial(fixture), 0, 0, 0));
        int seed = 0x12345678;
        for (int iter = 0; iter < iterations; iter++) {
            int idx = 0;
            while (tree.get(idx).terminal == 0) {
                Node n = tree.get(idx);
                boolean expanded = false;
                for (int col = 0; col < 7; col++) {
                    long bit = move(n.b.mask, col);
                    if (bit != 0 && n.child[col] == 0) {
                        Board b = play(n.b, bit);
                        int terminal =
                            won(n.b.cur | bit) ? (n.depth % 2 != 0 ? 1 : 3) : (!hasMove(b.mask) ? 2 : 0);
                        n.child[col] = tree.size();
                        tree.add(new Node(b, idx, n.depth + 1, terminal));
                        idx = n.child[col];
                        expanded = true;
                        break;
                    }
                }
                if (expanded)
                    break;
                long best = 0;
                int chosen = 0;
                for (int c = 0; c < 7; c++) {
                    int child = n.child[c];
                    if (child == 0)
                        continue;
                    Node x = tree.get(child);
                    long gain = n.depth % 2 != 0 ? 2L * x.visits - x.points : x.points;
                    long value = gain * 1000000 / x.visits + (long)n.visits * 1000000 / x.visits;
                    if (chosen == 0 || value > best) {
                        best = value;
                        chosen = child;
                    }
                }
                idx = chosen;
            }
            int points;
            Node leaf = tree.get(idx);
            if (leaf.terminal != 0)
                points = leaf.terminal - 1;
            else {
                Board b = leaf.b;
                int depth = leaf.depth;
                for (;;) {
                    int count = 0;
                    for (int c = 0; c < 7; c++)
                        if (move(b.mask, c) != 0)
                            count++;
                    if (count == 0) {
                        points = 1;
                        break;
                    }
                    seed = next(seed);
                    int selected = (int)(Integer.toUnsignedLong(seed) % count);
                    long bit = 0;
                    for (int c = 0; c < 7; c++) {
                        bit = move(b.mask, c);
                        if (bit != 0) {
                            if (selected == 0)
                                break;
                            selected--;
                        }
                    }
                    if (won(b.cur | bit)) {
                        points = depth % 2 != 0 ? 0 : 2;
                        break;
                    }
                    b = play(b, bit);
                    depth++;
                }
            }
            for (;;) {
                Node n = tree.get(idx);
                n.visits++;
                n.points += points;
                if (idx == 0)
                    break;
                idx = n.parent;
            }
        }
        out.nodes = tree.size();
        int best = 0;
        Node root = tree.get(0);
        for (int c = 0; c < 7; c++) {
            int child = root.child[c];
            if (child != 0) {
                out.visits[c] = tree.get(child).visits;
                out.points[c] = tree.get(child).points;
            }
            if (out.visits[c] > best) {
                best = out.visits[c];
                out.best = c;
            }
        }
    }
    static int[] life(int gens, int size) {
        int stride = size / 32, len = stride * size;
        int[] a = new int[len], b = new int[len];
        int seed = 0x12345678;
        for (int i = 0; i < len; i++) {
            seed = next(seed);
            a[i] = seed;
        }
        for (int gen = 0; gen < gens; gen++) {
            for (int y = 0; y < size; y++)
                for (int x = 0; x < stride; x++) {
                    int i = y * stride + x, above = y > 0 ? a[i - stride] : 0, center = a[i],
                        below = y + 1 < size ? a[i + stride] : 0;
                    int[] m = {(above << 1) | (y > 0 && x > 0 ? a[i - stride - 1] >>> 31 : 0),
                               above,
                               (above >>> 1) | (y > 0 && x + 1 < stride ? a[i - stride + 1] << 31 : 0),
                               (center << 1) | (x > 0 ? a[i - 1] >>> 31 : 0),
                               (center >>> 1) | (x + 1 < stride ? a[i + 1] << 31 : 0),
                               (below << 1) | (y + 1 < size && x > 0 ? a[i + stride - 1] >>> 31 : 0),
                               below,
                               (below >>> 1) |
                                   (y + 1 < size && x + 1 < stride ? a[i + stride + 1] << 31 : 0)};
                    int ones = 0, twos = 0, fours = 0, eights = 0;
                    for (int w : m) {
                        int c1 = ones & w;
                        ones ^= w;
                        int c2 = twos & c1;
                        twos ^= c1;
                        int c3 = fours & c2;
                        fours ^= c2;
                        eights ^= c3;
                    }
                    b[i] = twos & ~fours & ~eights & (ones | center);
                }
            int[] t = a;
            a = b;
            b = t;
        }
        return a;
    }
    public static void main(String[] args) throws Exception {
        int mode = Integer.parseInt(args[0]), amount = Integer.parseInt(args[1]),
            parameter = Integer.parseInt(args[2]);
        Result out = new Result();
        long start = System.nanoTime();
        int[] grid = null;
        if (mode == 0)
            alphaBeta(amount, parameter, out);
        else if (mode == 1)
            mcts(amount, parameter, out);
        else
            grid = life(amount, parameter);
        out.elapsed = System.nanoTime() - start;
        if (mode == 2) {
            ByteBuffer bytes = ByteBuffer.allocate(grid.length * 4).order(ByteOrder.LITTLE_ENDIAN);
            for (int word : grid)
                bytes.putInt(word);
            Files.write(Path.of(args[3]), bytes.array());
        }
        System.out.println("{\"elapsed_ns\":" + out.elapsed + ",\"nodes\":" + out.nodes +
                           ",\"best\":" + out.best + ",\"scores\":" + Arrays.toString(out.scores) +
                           ",\"visits\":" + Arrays.toString(out.visits) +
                           ",\"points\":" + Arrays.toString(out.points) + "}");
    }
}
