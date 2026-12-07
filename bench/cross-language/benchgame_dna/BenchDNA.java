import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;

public final class BenchDNA {
    static final class Node {
        Node left, right;
        Node(Node left, Node right) {
            this.left = left;
            this.right = right;
        }
        long check() { return left == null ? 1 : 1 + left.check() + right.check(); }
    }
    static Node makeTree(int depth) {
        return depth == 0 ? new Node(null, null) : new Node(makeTree(depth - 1), makeTree(depth - 1));
    }
    static byte[] fasta(int size, byte[] t) {
        int n = size / 10, seed = 42, p = 0;
        int[] lengths = {2 * n, 3 * n, size - 5 * n}, headers = {543, 565, 590}, lens = {22, 25, 30};
        byte[] out = new byte[size + size / 60 + 256];
        double[] ip = {.27, .12, .12, .27, .02, .02, .02, .02, .02, .02, .02, .02, .02, .02, .02};
        double[] hp = {.3029549426680, .1979883004921, .1975473066391, .3015094502008};
        double[] iub = new double[15], homo = new double[4];
        double sum = 0;
        for (int i = 0; i < 15; i++) {
            sum += ip[i];
            iub[i] = sum;
        }
        sum = 0;
        for (int i = 0; i < 4; i++) {
            sum += hp[i];
            homo[i] = sum;
        }
        byte[] ib = "acgtBDHKMNRSVWY".getBytes(java.nio.charset.StandardCharsets.US_ASCII),
               hb = "acgt".getBytes(java.nio.charset.StandardCharsets.US_ASCII);
        for (int r = 0; r < 3; r++) {
            System.arraycopy(t, headers[r], out, p, lens[r]);
            p += lens[r];
            for (int i = 0; i < lengths[r]; i++) {
                byte base;
                if (r == 0)
                    base = t[i % 287];
                else {
                    seed = (seed * 3877 + 29573) % 139968;
                    double random = (double)seed / 139968.0;
                    int index = 0;
                    if (r == 1) {
                        while (index < 14 && random >= iub[index])
                            index++;
                        base = ib[index];
                    } else {
                        while (index < 3 && random >= homo[index])
                            index++;
                        base = hb[index];
                    }
                }
                out[p++] = base;
                if (i % 60 == 59)
                    out[p++] = '\n';
            }
            if (lengths[r] % 60 != 0)
                out[p++] = '\n';
        }
        return java.util.Arrays.copyOf(out, p);
    }
    static byte[] reverse(byte[] in, byte[] t) {
        byte[] out = new byte[in.length + in.length / 60 + 256];
        int pos = 0, p = 0;
        while (pos < in.length) {
            if (in[pos] != '>')
                throw new IllegalArgumentException("invalid FASTA");
            while (pos < in.length) {
                byte c = in[pos++];
                out[p++] = c;
                if (c == '\n')
                    break;
            }
            int start = pos;
            while (pos < in.length && in[pos] != '>')
                pos++;
            int cursor = pos, line = 0;
            while (cursor > start) {
                byte c = in[--cursor];
                if (c != '\n' && c != '\r') {
                    byte other = t[287 + (c & 255)];
                    if (other == 0)
                        throw new IllegalArgumentException("invalid base");
                    out[p++] = other;
                    if (++line == 60) {
                        out[p++] = '\n';
                        line = 0;
                    }
                }
            }
            if (line != 0)
                out[p++] = '\n';
        }
        return java.util.Arrays.copyOf(out, p);
    }
    static byte[] read(String path) throws IOException {
        try (var in = Files.newInputStream(Path.of(path)); var out = new java.io.ByteArrayOutputStream()) {
            byte[] block = new byte[65536];
            int n;
            while ((n = in.read(block)) != -1)
                out.write(block, 0, n);
            return out.toByteArray();
        }
    }
    public static void main(String[] args) throws IOException {
        if (args.length != 5)
            throw new IllegalArgumentException("usage: op size tables input");
        int op = Integer.parseInt(args[0]), size = Integer.parseInt(args[1]);
        int iterations = Integer.parseInt(args[4]);
        if (iterations < 1)
            throw new IllegalArgumentException("invalid iterations");
        if (op == 0) {
            System.out.println(makeTree(size + 1).check());
            Node retained = makeTree(size);
            System.out.println(retained.check());
            for (int i = 0; i < iterations; i++)
                System.out.println(makeTree(size).check());
            System.out.println(retained.check());
            return;
        }
        byte[] tables = read(args[2]);
        if (tables.length != 620)
            throw new IllegalArgumentException("bad tables");
        byte[] result;
        if (op == 1)
            result = fasta(size, tables);
        else if (op == 2)
            result = reverse(read(args[3]), tables);
        else
            throw new IllegalArgumentException("invalid operation");
        System.out.write(result);
    }
}
