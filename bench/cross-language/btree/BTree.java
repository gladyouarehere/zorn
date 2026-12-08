/* Java port of the B+ tree key-value and WAL benchmark (see btree.c).
 *
 *   java BTree memory N ROUNDS
 *   java BTree wal N ROUNDS DIR GROUP
 *
 * A line-by-line port of the C reference: the same node layout, split,
 * borrow and merge rules give the same tree shape. Nodes come from `new`;
 * dropped nodes are reclaimed by the garbage collector. */
import java.io.IOException;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.channels.FileChannel;
import java.nio.charset.StandardCharsets;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.nio.file.StandardOpenOption;
import java.nio.file.attribute.PosixFilePermissions;
import java.util.Arrays;
import java.util.EnumSet;

public final class BTree {
    static final int MAX_KEYS = 63;
    static final int MIN_KEYS = 31;
    static final long SCAN_LEN = 100;
    static final int PAGE = 4096;
    static final int RECORD = 32;
    static final int TORN = 20;
    static final int WAL_MAGIC = 0x57414C31;
    static final int OP_PUT = 1;
    static final int OP_DEL = 2;
    static final int FNV_INIT = (int) 2166136261L;

    static final class Node {
        boolean leaf;
        int n;
        final long[] keys = new long[MAX_KEYS];
        final long[] vals = new long[MAX_KEYS];
        final Node[] kids = new Node[MAX_KEYS + 1];
        Node next;

        Node(boolean leaf) { this.leaf = leaf; }
    }

    static final class Tree {
        Node root = new Node(true);
    }

    static void die(String what) {
        System.err.println("btree: " + what);
        System.err.flush();
        System.exit(1);
    }

    static long keyOf(long i) { return (i * 2654435761L) & 0xffffffffL; }
    static long valOf(long k) { return k ^ 0x5bd1e995L; }
    static int fnv(int h, long x) { return (h ^ (int) x) * 16777619; }

    /* First index i with k < keys[i], or n. */
    static int childIndex(Node n, long k) {
        int i = 0;
        while (i < n.n && k >= n.keys[i]) i++;
        return i;
    }

    /* First index i with keys[i] >= k, or n. */
    static int lowerBound(Node n, long k) {
        int i = 0;
        while (i < n.n && n.keys[i] < k) i++;
        return i;
    }

    static void splitChild(Node parent, int i) {
        Node c = parent.kids[i];
        Node r = new Node(c.leaf);
        long sep;
        if (c.leaf) {
            /* left keeps 32, right takes 31; the separator is copied up */
            for (int j = 0; j < MAX_KEYS - 32; j++) {
                r.keys[j] = c.keys[32 + j];
                r.vals[j] = c.vals[32 + j];
            }
            r.n = MAX_KEYS - 32;
            c.n = 32;
            r.next = c.next;
            c.next = r;
            sep = r.keys[0];
        } else {
            /* left keeps 31 keys, key 31 moves up, right takes 31 */
            for (int j = 0; j < MAX_KEYS - 32; j++) r.keys[j] = c.keys[32 + j];
            for (int j = 0; j <= MAX_KEYS - 32; j++) r.kids[j] = c.kids[32 + j];
            r.n = MAX_KEYS - 32;
            sep = c.keys[31];
            c.n = 31;
        }
        for (int j = parent.n; j > i; j--) {
            parent.keys[j] = parent.keys[j - 1];
            parent.kids[j + 1] = parent.kids[j];
        }
        parent.keys[i] = sep;
        parent.kids[i + 1] = r;
        parent.n++;
    }

    /* Inserts or replaces; returns true when the key was new. */
    static boolean treePut(Tree t, long k, long v) {
        if (t.root.n == MAX_KEYS) {
            Node r = new Node(false);
            r.kids[0] = t.root;
            t.root = r;
            splitChild(r, 0);
        }
        Node n = t.root;
        for (;;) {
            if (n.leaf) {
                int pos = lowerBound(n, k);
                if (pos < n.n && n.keys[pos] == k) {
                    n.vals[pos] = v;
                    return false;
                }
                for (int j = n.n; j > pos; j--) {
                    n.keys[j] = n.keys[j - 1];
                    n.vals[j] = n.vals[j - 1];
                }
                n.keys[pos] = k;
                n.vals[pos] = v;
                n.n++;
                return true;
            }
            int i = childIndex(n, k);
            if (n.kids[i].n == MAX_KEYS) {
                splitChild(n, i);
                if (k >= n.keys[i]) i++;
            }
            n = n.kids[i];
        }
    }

    /* Returns the value, or -1 when the key is absent (values are below 2^32). */
    static long treeGet(Tree t, long k) {
        Node n = t.root;
        while (!n.leaf) n = n.kids[childIndex(n, k)];
        int pos = lowerBound(n, k);
        if (pos < n.n && n.keys[pos] == k) return n.vals[pos];
        return -1;
    }

    static void borrowLeft(Node parent, int i) {
        Node l = parent.kids[i - 1], c = parent.kids[i];
        for (int j = c.n; j > 0; j--) c.keys[j] = c.keys[j - 1];
        if (c.leaf) {
            for (int j = c.n; j > 0; j--) c.vals[j] = c.vals[j - 1];
            c.keys[0] = l.keys[l.n - 1];
            c.vals[0] = l.vals[l.n - 1];
            parent.keys[i - 1] = c.keys[0];
        } else {
            for (int j = c.n + 1; j > 0; j--) c.kids[j] = c.kids[j - 1];
            c.keys[0] = parent.keys[i - 1];
            c.kids[0] = l.kids[l.n];
            parent.keys[i - 1] = l.keys[l.n - 1];
        }
        l.n--;
        c.n++;
    }

    static void borrowRight(Node parent, int i) {
        Node c = parent.kids[i], r = parent.kids[i + 1];
        if (c.leaf) {
            c.keys[c.n] = r.keys[0];
            c.vals[c.n] = r.vals[0];
            for (int j = 0; j < r.n - 1; j++) {
                r.keys[j] = r.keys[j + 1];
                r.vals[j] = r.vals[j + 1];
            }
            parent.keys[i] = r.keys[0];
        } else {
            c.keys[c.n] = parent.keys[i];
            c.kids[c.n + 1] = r.kids[0];
            parent.keys[i] = r.keys[0];
            for (int j = 0; j < r.n - 1; j++) r.keys[j] = r.keys[j + 1];
            for (int j = 0; j < r.n; j++) r.kids[j] = r.kids[j + 1];
        }
        c.n++;
        r.n--;
    }

    /* Merges kids[i + 1] into kids[i] and drops it. */
    static void merge(Node parent, int i) {
        Node l = parent.kids[i], r = parent.kids[i + 1];
        if (l.leaf) {
            for (int j = 0; j < r.n; j++) {
                l.keys[l.n + j] = r.keys[j];
                l.vals[l.n + j] = r.vals[j];
            }
            l.n += r.n;
            l.next = r.next;
        } else {
            l.keys[l.n] = parent.keys[i];
            for (int j = 0; j < r.n; j++) l.keys[l.n + 1 + j] = r.keys[j];
            for (int j = 0; j <= r.n; j++) l.kids[l.n + 1 + j] = r.kids[j];
            l.n += 1 + r.n;
        }
        for (int j = i; j < parent.n - 1; j++) {
            parent.keys[j] = parent.keys[j + 1];
            parent.kids[j + 1] = parent.kids[j + 2];
        }
        parent.kids[parent.n] = null;
        parent.n--;
    }

    /* Gives kids[i] (which has MIN_KEYS) one more key; returns the index of the
     * child that now covers the range kids[i] covered. */
    static int fill(Node parent, int i) {
        if (i > 0 && parent.kids[i - 1].n > MIN_KEYS) {
            borrowLeft(parent, i);
            return i;
        }
        if (i < parent.n && parent.kids[i + 1].n > MIN_KEYS) {
            borrowRight(parent, i);
            return i;
        }
        if (i < parent.n) {
            merge(parent, i);
            return i;
        }
        merge(parent, i - 1);
        return i - 1;
    }

    /* Removes a key; returns true when it was present. */
    static boolean treeDel(Tree t, long k) {
        Node n = t.root;
        boolean found = false;
        for (;;) {
            if (n.leaf) {
                int pos = lowerBound(n, k);
                if (pos < n.n && n.keys[pos] == k) {
                    for (int j = pos; j < n.n - 1; j++) {
                        n.keys[j] = n.keys[j + 1];
                        n.vals[j] = n.vals[j + 1];
                    }
                    n.n--;
                    found = true;
                }
                break;
            }
            int i = childIndex(n, k);
            if (n.kids[i].n == MIN_KEYS) i = fill(n, i);
            n = n.kids[i];
        }
        if (!t.root.leaf && t.root.n == 0) t.root = t.root.kids[0];
        return found;
    }

    /* Accumulator for scans: the running digest. */
    static final class Fold {
        int h = FNV_INIT;
    }

    /* Folds up to `limit` entries with key >= start into f.h; returns the count. */
    static long treeScan(Tree t, long start, long limit, Fold f) {
        Node n = t.root;
        while (!n.leaf) n = n.kids[childIndex(n, start)];
        int pos = lowerBound(n, start);
        long seen = 0;
        int h = f.h;
        while (n != null && seen < limit) {
            if (pos == n.n) {
                n = n.next;
                pos = 0;
                continue;
            }
            h = fnv(fnv(h, n.keys[pos]), n.vals[pos]);
            pos++;
            seen++;
        }
        f.h = h;
        return seen;
    }

    static final class Shape {
        long height, nodes, leaves, count;
        int fnv = FNV_INIT;
    }

    static void shapeWalk(Node n, long depth, Shape s) {
        s.nodes++;
        if (n.leaf) {
            s.leaves++;
            if (depth > s.height) s.height = depth;
            return;
        }
        for (int i = 0; i <= n.n; i++) shapeWalk(n.kids[i], depth + 1, s);
    }

    /* Height, node and leaf counts, and the full-scan digest. */
    static Shape treeShape(Tree t) {
        Shape s = new Shape();
        shapeWalk(t.root, 1, s);
        Node n = t.root;
        while (!n.leaf) n = n.kids[0];
        for (; n != null; n = n.next)
            for (int i = 0; i < n.n; i++) {
                s.fnv = fnv(fnv(s.fnv, n.keys[i]), n.vals[i]);
                s.count++;
            }
        return s;
    }

    /* ---- output ------------------------------------------------------------- */

    static final StringBuilder out = new StringBuilder();

    static String u32(int x) { return Integer.toUnsignedString(x); }

    static void printShape(String name, Shape s) {
        out.append('"').append(name).append("\":{\"height\":").append(s.height).append(",\"nodes\":").append(s.nodes)
            .append(",\"leaves\":").append(s.leaves).append(",\"count\":").append(s.count).append(",\"fnv\":")
            .append(u32(s.fnv)).append('}');
    }

    /* Nearest-rank percentiles of n > 0 samples; sorts them. */
    static void printLatency(String name, long[] v, long n) {
        Arrays.sort(v, 0, (int) n);
        out.append('"').append(name).append("\":{\"p50\":").append(v[(int) ((500 * n + 999) / 1000 - 1)])
            .append(",\"p95\":").append(v[(int) ((950 * n + 999) / 1000 - 1)]).append(",\"p99\":")
            .append(v[(int) ((990 * n + 999) / 1000 - 1)]).append(",\"max\":").append(v[(int) (n - 1)]).append('}');
    }

    /* ---- memory mode ---------------------------------------------------------- */

    static void memoryRound(long n, boolean latency, long[][] lat) {
        Tree t = new Tree();
        long[] ns = new long[5];
        long t0, tick = 0;
        long scans = n / SCAN_LEN;

        t0 = System.nanoTime();
        for (long i = 0; i < n; i++) {
            if (latency) tick = System.nanoTime();
            long k = keyOf(i);
            if (!treePut(t, k, valOf(k))) die("duplicate insert");
            if (latency) lat[0][(int) i] = System.nanoTime() - tick;
        }
        ns[0] = System.nanoTime() - t0;
        Shape inserted = treeShape(t);

        long hits = 0;
        int lookupFnv = FNV_INIT;
        t0 = System.nanoTime();
        for (long j = 0; j < n; j++) {
            if (latency) tick = System.nanoTime();
            long k = j % 4 == 3 ? keyOf(n + j) : keyOf(j);
            long v = treeGet(t, k);
            if (v >= 0) {
                hits++;
                lookupFnv = fnv(lookupFnv, v);
            }
            if (latency) lat[1][(int) j] = System.nanoTime() - tick;
        }
        ns[1] = System.nanoTime() - t0;

        long entries = 0;
        Fold scanFnv = new Fold();
        t0 = System.nanoTime();
        for (long j = 0; j < scans; j++) {
            if (latency) tick = System.nanoTime();
            entries += treeScan(t, keyOf(j * 7919 % n), SCAN_LEN, scanFnv);
            if (latency) lat[2][(int) j] = System.nanoTime() - tick;
        }
        ns[2] = System.nanoTime() - t0;

        Fold fullFnv = new Fold();
        t0 = System.nanoTime();
        long full = treeScan(t, 0, Long.MAX_VALUE, fullFnv);
        ns[3] = System.nanoTime() - t0;

        long removed = 0;
        t0 = System.nanoTime();
        for (long j = 0; j < n; j += 2) {
            if (latency) tick = System.nanoTime();
            removed += treeDel(t, keyOf(j)) ? 1 : 0;
            if (latency) lat[3][(int) (j / 2)] = System.nanoTime() - tick;
        }
        ns[4] = System.nanoTime() - t0;
        Shape deleted = treeShape(t);
        t.root = null;

        out.append("{\"ns\":{\"insert\":").append(ns[0]).append(",\"lookup\":").append(ns[1]).append(",\"scan\":")
            .append(ns[2]).append(",\"full_scan\":").append(ns[3]).append(",\"delete\":").append(ns[4])
            .append("},\"check\":{");
        printShape("inserted", inserted);
        out.append(",\"lookup\":{\"hits\":").append(hits).append(",\"fnv\":").append(u32(lookupFnv))
            .append("},\"scan\":{\"scans\":").append(scans).append(",\"entries\":").append(entries).append(",\"fnv\":")
            .append(u32(scanFnv.h)).append("},\"full_scan\":{\"count\":").append(full).append(",\"fnv\":")
            .append(u32(fullFnv.h)).append("},\"delete\":{\"removed\":").append(removed).append("},");
        printShape("deleted", deleted);
        out.append('}');
        if (latency) {
            out.append(",\"latency\":{");
            printLatency("insert", lat[0], n);
            out.append(',');
            printLatency("lookup", lat[1], n);
            out.append(',');
            printLatency("scan", lat[2], scans);
            out.append(',');
            printLatency("delete", lat[3], (n + 1) / 2);
            out.append('}');
        }
        out.append('}');
    }

    /* ---- WAL mode ------------------------------------------------------------- */

    static final class Wal {
        FileChannel ch;
        long group;
        final ByteBuffer page = ByteBuffer.allocate(PAGE).order(ByteOrder.LITTLE_ENDIAN);
        int used;
        long records, bytes, fsyncs;
        long[] syncLat;
    }

    static int recordCheck(int op, long k, long v, int seq) {
        int h = FNV_INIT;
        h = fnv(h, WAL_MAGIC);
        h = fnv(h, op);
        h = fnv(h, k & 0xffffffffL);
        h = fnv(h, k >>> 32);
        h = fnv(h, v & 0xffffffffL);
        h = fnv(h, v >>> 32);
        return fnv(h, seq);
    }

    static void encode(ByteBuffer p, int at, int op, long k, long v, int seq) {
        p.putInt(at, WAL_MAGIC);
        p.putInt(at + 4, op);
        p.putLong(at + 8, k);
        p.putLong(at + 16, v);
        p.putInt(at + 24, seq);
        p.putInt(at + 28, recordCheck(op, k, v, seq));
    }

    static void writeAll(FileChannel ch, ByteBuffer p, int len) {
        p.limit(len).position(0);
        try {
            while (p.hasRemaining()) {
                if (ch.write(p) <= 0) die("WAL write failed");
            }
        } catch (IOException e) {
            die("WAL write failed");
        }
        p.clear();
    }

    static void walFlush(Wal w) {
        writeAll(w.ch, w.page, w.used);
        w.bytes += w.used;
        w.used = 0;
    }

    static void walSync(Wal w, boolean latency) {
        long tick = latency ? System.nanoTime() : 0;
        walFlush(w);
        try {
            w.ch.force(false);
        } catch (IOException e) {
            die("fdatasync failed");
        }
        if (latency) w.syncLat[(int) w.fsyncs] = System.nanoTime() - tick;
        w.fsyncs++;
    }

    static void walAppend(Wal w, int op, long k, long v, boolean latency) {
        encode(w.page, w.used, op, k, v, (int) w.records);
        w.used += RECORD;
        w.records++;
        if (w.used == PAGE) walFlush(w);
        if (w.group != 0 && Long.remainderUnsigned(w.records, w.group) == 0) walSync(w, latency);
    }

    static Shape recover(Path path, long[] result) {
        FileChannel ch = null;
        try {
            ch = FileChannel.open(path, StandardOpenOption.READ);
        } catch (IOException e) {
            die("cannot open the WAL for recovery");
        }
        Tree t = new Tree();
        ByteBuffer buf = ByteBuffer.allocate(PAGE + RECORD).order(ByteOrder.LITTLE_ENDIAN);
        byte[] raw = buf.array();
        int have = 0;
        long records = 0;
        for (;;) {
            buf.limit(have + PAGE).position(have);
            int r = 0;
            try {
                r = ch.read(buf);
            } catch (IOException e) {
                die("WAL read failed");
            }
            if (r <= 0) break;
            have += r;
            int at = 0;
            while (have - at >= RECORD) {
                int op = buf.getInt(at + 4), seq = buf.getInt(at + 24);
                long k = buf.getLong(at + 8), v = buf.getLong(at + 16);
                if (buf.getInt(at) != WAL_MAGIC || seq != (int) records
                    || buf.getInt(at + 28) != recordCheck(op, k, v, seq))
                    die("corrupt WAL record");
                if (op == OP_PUT)
                    treePut(t, k, v);
                else if (op == OP_DEL)
                    treeDel(t, k);
                else
                    die("unknown WAL operation");
                records++;
                at += RECORD;
            }
            System.arraycopy(raw, at, raw, 0, have - at);
            have -= at;
        }
        try {
            ch.close();
        } catch (IOException e) {
            die("close failed");
        }
        result[0] = records;
        result[1] = have;
        return treeShape(t);
    }

    static void walRound(long n, String dir, long group, boolean latency, long[] lat, long[] syncLat) {
        String pathText = dir + "/btree.wal";
        if (pathText.getBytes(StandardCharsets.UTF_8).length >= 4096) die("directory path too long");
        Path path = Paths.get(pathText);
        Wal w = new Wal();
        w.group = group;
        w.syncLat = syncLat;
        try {
            w.ch = FileChannel.open(path,
                EnumSet.of(StandardOpenOption.WRITE, StandardOpenOption.CREATE, StandardOpenOption.TRUNCATE_EXISTING),
                PosixFilePermissions.asFileAttribute(PosixFilePermissions.fromString("rw-------")));
        } catch (IOException | UnsupportedOperationException e) {
            die("cannot create the WAL");
        }
        Tree t = new Tree();
        long[] ns = new long[2];
        long tick = 0, m = 0;

        long t0 = System.nanoTime();
        for (long i = 0; i < n; i++, m++) {
            if (latency) tick = System.nanoTime();
            long k = keyOf(i);
            walAppend(w, OP_PUT, k, valOf(k), latency);
            treePut(t, k, valOf(k));
            if (latency) lat[(int) m] = System.nanoTime() - tick;
        }
        for (long j = 0; j < n; j += 2, m++) {
            if (latency) tick = System.nanoTime();
            walAppend(w, OP_DEL, keyOf(j), 0, latency);
            treeDel(t, keyOf(j));
            if (latency) lat[(int) m] = System.nanoTime() - tick;
        }
        if (group != 0 && Long.remainderUnsigned(w.records, group) != 0)
            walSync(w, latency);
        else
            walFlush(w);
        ns[0] = System.nanoTime() - t0;
        Shape live = treeShape(t);
        t.root = null;

        /* The crash: the first TORN bytes of the next record reach the file. */
        ByteBuffer tail = ByteBuffer.allocate(RECORD).order(ByteOrder.LITTLE_ENDIAN);
        encode(tail, 0, OP_PUT, keyOf(n), valOf(keyOf(n)), (int) w.records);
        writeAll(w.ch, tail, TORN);
        try {
            w.ch.close();
        } catch (IOException e) {
            die("close failed");
        }

        long[] rec = new long[2];
        t0 = System.nanoTime();
        Shape recovered = recover(path, rec);
        ns[1] = System.nanoTime() - t0;

        out.append("{\"ns\":{\"wal_write\":").append(ns[0]).append(",\"recovery\":").append(ns[1])
            .append("},\"check\":{\"written\":{\"records\":").append(w.records).append(",\"bytes\":")
            .append(w.bytes + TORN).append(",\"fsyncs\":").append(w.fsyncs).append("},");
        printShape("live", live);
        out.append(",\"recovered\":{\"records\":").append(rec[0]).append(",\"torn_bytes\":").append(rec[1])
            .append("},");
        printShape("recovered_tree", recovered);
        out.append('}');
        if (latency) {
            out.append(",\"latency\":{");
            printLatency("wal_write", lat, m);
            if (group != 0) {
                out.append(',');
                printLatency("fsync", syncLat, w.fsyncs);
            }
            out.append('}');
        }
        out.append('}');
    }

    static final long PARSE_LIMIT = Long.divideUnsigned(-1L - 9, 10);

    static long parseU64(String s) {
        if (s.isEmpty()) die("bad number");
        long v = 0;
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            if (c < '0' || c > '9' || Long.compareUnsigned(v, PARSE_LIMIT) > 0) die("bad number");
            v = v * 10 + (c - '0');
        }
        return v;
    }

    public static void main(String[] argv) {
        boolean wal = argv.length == 5 && argv[0].equals("wal");
        if (!wal && !(argv.length == 3 && argv[0].equals("memory")))
            die("usage: btree memory N ROUNDS | btree wal N ROUNDS DIR GROUP");
        long n = parseU64(argv[1]), rounds = parseU64(argv[2]);
        long group = wal ? parseU64(argv[4]) : 0;
        if (Long.compareUnsigned(n, SCAN_LEN) < 0 || Long.compareUnsigned(n, 10000000) > 0 || rounds == 0)
            die("need 100 <= N <= 10000000 and ROUNDS >= 1");
        long mutations = n + (n + 1) / 2;
        /* The WAL mode uses only the first two sample buffers. */
        long[][] lat = new long[4][];
        for (int i = 0; i < 4; i++) lat[i] = wal && i >= 2 ? null : new long[(int) (mutations + 1)];
        out.append("{\"mode\":\"").append(wal ? "wal" : "memory").append("\",\"n\":").append(n).append(",\"group\":")
            .append(Long.toUnsignedString(group)).append(",\"rounds\":[");
        /* ROUNDS throughput rounds, then one round that times every operation. */
        for (long r = 0; Long.compareUnsigned(r, rounds) <= 0; r++) {
            if (r == rounds) out.append("],\"latency_round\":");
            else if (r != 0) out.append(',');
            if (wal)
                walRound(n, argv[3], group, r == rounds, lat[0], lat[1]);
            else
                memoryRound(n, r == rounds, lat);
        }
        out.append("}\n");
        System.out.print(out);
        System.out.flush();
        if (System.out.checkError()) die("stdout write failed");
    }
}
