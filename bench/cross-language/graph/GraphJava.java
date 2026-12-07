import java.io.BufferedWriter;
import java.io.OutputStreamWriter;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Comparator;
import java.util.Collections;
import java.util.PriorityQueue;

public final class GraphJava {
    record Edge(int to, int weight) {}
    record Item(int key, int vertex, int distance) {}
    record Result(long checksum, ArrayList<Integer> order, ArrayList<Integer> path) {}
    static int width(int n) {
        return switch (n) {
            case 16 -> 4;
            case 100 -> 10;
            case 10000 -> 100;
            case 50000 -> 200;
            case 200000 -> 400;
            default -> throw new IllegalArgumentException("size");
        };
    }
    static boolean wall(int v, int w) { return v / w != 0 && v % w != w - 1 && (v * 31 + 12345) % 7 == 0; }
    static Result run(int n, int mode) {
        int w = width(n);
        long seed = 12345;
        ArrayList<ArrayList<Edge>> g = new ArrayList<>(n);
        for (int i = 0; i < n; i++) {
            ArrayList<Edge> edges = new ArrayList<>(4);
            g.add(edges);
            if (mode == 4) {
                if (!wall(i, w)) {
                    if (i >= w && !wall(i - w, w))
                        edges.add(new Edge(i - w, 1));
                    if (i % w + 1 < w && !wall(i + 1, w))
                        edges.add(new Edge(i + 1, 1));
                    if (i + w < n && !wall(i + w, w))
                        edges.add(new Edge(i + w, 1));
                    if (i % w > 0 && !wall(i - 1, w))
                        edges.add(new Edge(i - 1, 1));
                }
            } else {
                if (mode != 3)
                    edges.add(new Edge((i + 1) % n, (i * 17 + 12345) % 9 + 1));
                for (int k = 0; k < 3; k++) {
                    seed = (seed * 1664525 + 1013904223) & 0xffffffffL;
                    long a = seed;
                    seed = (seed * 1664525 + 1013904223) & 0xffffffffL;
                    if (mode == 3) {
                        if (i + 1 < n)
                            edges.add(new Edge(i + 1 + (int)(a % (n - i - 1)), 1));
                    } else
                        edges.add(new Edge((int)(a % n), (int)(seed % 9) + 1));
                }
            }
        }
        ArrayList<Integer> order = new ArrayList<>(n), path = new ArrayList<>();
        long checksum = 0;
        if (mode == 0 || mode == 4) {
            int[] dist = new int[n];
            Arrays.fill(dist, 1073741823);
            boolean[] seen = new boolean[n];
            int[] previous = new int[n];
            dist[0] = 0;
            PriorityQueue<Item> heap =
                new PriorityQueue<>(Comparator.comparingInt(Item::key).thenComparingInt(Item::vertex));
            heap.add(new Item(mode == 4 ? w - 1 + n / w - 1 : 0, 0, 0));
            while (!heap.isEmpty()) {
                Item x = heap.remove();
                int v = x.vertex();
                if (seen[v] || x.distance() != dist[v])
                    continue;
                seen[v] = true;
                order.add(v);
                if (mode == 4 && v == n - 1)
                    break;
                for (Edge e : g.get(v)) {
                    int next = x.distance() + e.weight();
                    if (next < dist[e.to()]) {
                        dist[e.to()] = next;
                        if (mode == 4)
                            previous[e.to()] = v;
                        int h = mode == 4 ? w - 1 - e.to() % w + n / w - 1 - e.to() / w : 0;
                        heap.add(new Item(next + h, e.to(), next));
                    }
                }
            }
            if (mode == 4) {
                checksum = dist[n - 1];
                for (int v = n - 1; v != 0; v = previous[v])
                    path.add(v);
                path.add(0);
                Collections.reverse(path);
            } else
                for (int i = 0; i < n; i++)
                    checksum += (long)(i + 1) * dist[i];
        } else {
            ArrayList<Integer> q = new ArrayList<>(n);
            int head = 0;
            boolean[] seen = new boolean[n];
            int[] degree = new int[n];
            if (mode == 3) {
                for (var edges : g)
                    for (var e : edges)
                        degree[e.to()]++;
                for (int i = 0; i < n; i++)
                    if (degree[i] == 0)
                        q.add(i);
            } else {
                seen[0] = true;
                q.add(0);
            }
            while (head < q.size()) {
                int v = mode == 2 ? q.remove(q.size() - 1) : q.get(head++);
                order.add(v);
                for (Edge e : g.get(v)) {
                    int to = e.to();
                    if (mode == 3) {
                        if (--degree[to] == 0)
                            q.add(to);
                    } else if (!seen[to]) {
                        seen[to] = true;
                        q.add(to);
                    }
                }
            }
            checksum = order.size();
        }
        return new Result(checksum, order, path);
    }
    public static void main(String[] args) throws Exception {
        int n = Integer.parseInt(args[0]), mode = Integer.parseInt(args[1]);
        long start = System.nanoTime();
        Result r = run(n, mode);
        long elapsed = System.nanoTime() - start;
        BufferedWriter out = new BufferedWriter(new OutputStreamWriter(System.out));
        out.write("{\"checksum\":" + r.checksum() + ",\"elapsed_ns\":" + elapsed + ",\"order\":[");
        boolean first = true;
        for (int v : r.order()) {
            if (!first)
                out.write(',');
            first = false;
            out.write(Integer.toString(v));
        }
        out.write("],\"path\":[");
        first = true;
        for (int v : r.path()) {
            if (!first)
                out.write(',');
            first = false;
            out.write(Integer.toString(v));
        }
        out.write("]}\n");
        out.flush();
    }
}
