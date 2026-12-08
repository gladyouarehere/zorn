// Thompson NFA simulation, lazily built DFA, and source lexer (README.md),
// ported from kernels.c with the I/O of native.c.
// usage: OP PROGRAM INPUT, where OP is nfa, dfa or lex (lex ignores PROGRAM).
import java.io.IOException;
import java.io.PrintStream;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Arrays;

public final class RegexLexer {
    static final int OP_MATCH = 0, OP_RANGE = 1, OP_SPLIT = 2, OP_JMP = 3;
    static final int DFA_LIMIT = 10000;

    static final class Invalid extends Exception {
        Invalid() { super("invalid program or DFA state limit", null, false, false); }
    }

    static final class Nfa {
        final int n, start;
        final byte[] op;
        final int[] lo, hi, x, y;
        final int[] mark;  // visited marks of the current closure
        int gen;
        final int[] stack;

        Nfa(byte[] p) throws Invalid {
            if (p.length < 8 || p[0] != 'Z' || p[1] != 'R' || p[2] != 'X' || p[3] != '1') throw new Invalid();
            n = (p[4] & 0xFF) | (p[5] & 0xFF) << 8;
            start = (p[6] & 0xFF) | (p[7] & 0xFF) << 8;
            if (n == 0 || start >= n || p.length != 8 + (long) n * 8) throw new Invalid();
            op = new byte[n];
            lo = new int[n];
            hi = new int[n];
            x = new int[n];
            y = new int[n];
            mark = new int[n];
            stack = new int[n];
            for (int i = 0; i < n; ++i) {
                int q = 8 + i * 8;
                op[i] = p[q];
                lo[i] = p[q + 1] & 0xFF;
                hi[i] = p[q + 2] & 0xFF;
                x[i] = (p[q + 4] & 0xFF) | (p[q + 5] & 0xFF) << 8;
                y[i] = (p[q + 6] & 0xFF) | (p[q + 7] & 0xFF) << 8;
                if ((op[i] & 0xFF) > OP_JMP || x[i] >= n || y[i] >= n) throw new Invalid();
            }
        }

        void nextGen() {
            if (++gen == 0) {
                Arrays.fill(mark, 0);
                gen = 1;
            }
        }

        /** Adds the closure of s to list (RANGE and MATCH states only); returns the new length. */
        int add(int s, int[] list, int len) {
            // Marking on push keeps every state on the stack at most once.
            int top = 0;
            if (mark[s] == gen) return len;
            mark[s] = gen;
            stack[top++] = s;
            while (top > 0) {
                s = stack[--top];
                int a = 0, b = 0, count = 0;
                switch (op[s]) {
                    case OP_SPLIT -> { a = x[s]; b = y[s]; count = 2; }
                    case OP_JMP -> { a = x[s]; count = 1; }
                    default -> list[len++] = s;
                }
                if (count > 0 && mark[a] != gen) { mark[a] = gen; stack[top++] = a; }
                if (count > 1 && mark[b] != gen) { mark[b] = gen; stack[top++] = b; }
            }
            return len;
        }
    }

    /** Returns the position after the next '\n' at or after pos, or the input length. */
    static int nextLine(byte[] in, int pos) {
        int n = in.length;
        while (pos < n && in[pos] != '\n') ++pos;
        return pos < n ? pos + 1 : n;
    }

    static void rxNfa(byte[] prog, byte[] in, long[] out) throws Invalid {
        Nfa m = new Nfa(prog);
        int[] cur = new int[m.n], nxt = new int[m.n];
        long lines = 0, matched = 0, linesum = 0, steps = 0;
        int n = in.length, pos = 0;
        while (pos < n) {
            ++lines;
            m.nextGen();
            int len = m.add(m.start, cur, 0);
            boolean accept = false;
            for (int i = 0; i < len; ++i) accept |= m.op[cur[i]] == OP_MATCH;
            while (pos < n && in[pos] != '\n' && !accept) {
                int c = in[pos++] & 0xFF;
                m.nextGen();
                int nextLen = 0;
                for (int i = 0; i < len; ++i) {
                    int s = cur[i];
                    if (m.op[s] != OP_RANGE) continue;
                    ++steps;
                    if (m.lo[s] <= c && c <= m.hi[s]) nextLen = m.add(m.x[s], nxt, nextLen);
                }
                nextLen = m.add(m.start, nxt, nextLen);
                for (int i = 0; i < nextLen; ++i) accept |= m.op[nxt[i]] == OP_MATCH;
                int[] t = cur; cur = nxt; nxt = t;
                len = nextLen;
            }
            if (accept) { ++matched; linesum += lines; }
            pos = nextLine(in, pos);
        }
        out[0] = lines; out[1] = matched; out[2] = linesum; out[3] = steps;
    }

    static final class Dfa {
        final int[] trans = new int[DFA_LIMIT * 256];     // states * 256, -1 = not built yet
        final int[] offset = new int[DFA_LIMIT + 1];      // states + 1 offsets into members
        int[] members;
        final boolean[] accept = new boolean[DFA_LIMIT];
        final int[] table = new int[2 * DFA_LIMIT];       // open addressing, 2 * DFA_LIMIT slots
        int count, used;

        Dfa(int n) {
            // C reserves DFA_LIMIT * n members untouched; a Java array is zeroed
            // eagerly, so this one grows on demand up to that bound instead.
            members = new int[64 * n];
            Arrays.fill(table, -1);
        }

        /** Interns the sorted set; returns its state id or -1 at the limit. */
        int intern(Nfa m, int[] set, int len) {
            Arrays.sort(set, 0, len);
            int h = (int) 2166136261L;
            for (int i = 0; i < len; ++i) h = (h ^ set[i]) * 16777619;
            for (int slot = Integer.remainderUnsigned(h, 2 * DFA_LIMIT);; slot = (slot + 1) % (2 * DFA_LIMIT)) {
                int id = table[slot];
                if (id < 0) {
                    if (count == DFA_LIMIT) return -1;
                    id = count++;
                    table[slot] = id;
                    if (used + len > members.length)
                        members = Arrays.copyOf(members, Math.max(used + len, Math.min(DFA_LIMIT * m.n, 2 * members.length)));
                    System.arraycopy(set, 0, members, used, len);
                    used += len;
                    offset[id + 1] = used;
                    boolean acc = false;
                    for (int i = 0; i < len; ++i) acc |= m.op[set[i]] == OP_MATCH;
                    accept[id] = acc;
                    Arrays.fill(trans, id * 256, id * 256 + 256, -1);
                    return id;
                }
                int a = offset[id], b = offset[id + 1];
                if (b - a == len && Arrays.equals(members, a, b, set, 0, len)) return id;
            }
        }
    }

    static void rxDfa(byte[] prog, byte[] in, long[] out) throws Invalid {
        Nfa m = new Nfa(prog);
        int[] set = new int[m.n];
        Dfa d = new Dfa(m.n);
        m.nextGen();
        int initial = d.intern(m, set, m.add(m.start, set, 0));
        long lines = 0, matched = 0, linesum = 0;
        int n = in.length, pos = 0;
        while (pos < n) {
            ++lines;
            int s = initial;
            while (pos < n && in[pos] != '\n' && !d.accept[s]) {
                int c = in[pos++] & 0xFF;
                int t = d.trans[s * 256 + c];
                if (t < 0) {
                    m.nextGen();
                    int len = 0;
                    for (int i = d.offset[s]; i < d.offset[s + 1]; ++i) {
                        int q = d.members[i];
                        if (m.op[q] == OP_RANGE && m.lo[q] <= c && c <= m.hi[q]) len = m.add(m.x[q], set, len);
                    }
                    len = m.add(m.start, set, len);
                    t = d.intern(m, set, len);
                    if (t < 0) throw new Invalid();
                    d.trans[s * 256 + c] = t;
                }
                s = t;
            }
            if (d.accept[s]) { ++matched; linesum += lines; }
            pos = nextLine(in, pos);
        }
        out[0] = lines; out[1] = matched; out[2] = linesum; out[3] = d.count;
    }

    // --- Lexer ---------------------------------------------------------------

    static final int K_IDENT = 1, K_KEYWORD = 2, K_INT = 3, K_FLOAT = 4, K_STRING = 5, K_PUNCT = 6, K_COMMENT = 7;
    // Byte classes: 1 identifier start, 2 digit, 4 whitespace, 8 single-byte punctuation.
    static final int C_ALPHA = 1, C_DIGIT = 2, C_SPACE = 4, C_PUNCT = 8;

    static byte[] classes() {
        byte[] t = new byte[256];
        for (int c = 'A'; c <= 'Z'; ++c) t[c] = t[c + 32] = C_ALPHA;
        t['_'] = C_ALPHA;
        for (int c = '0'; c <= '9'; ++c) t[c] = C_DIGIT;
        t[' '] = t['\t'] = t['\r'] = t['\n'] = C_SPACE;
        for (char c : "{}()[],;:.+-*/%<>=!&|^~?@#".toCharArray()) t[c] = C_PUNCT;
        return t;
    }

    /** Keywords packed little-endian into an integer (all are at most 6 bytes). */
    static boolean keyword(byte[] s, int start, int len) {
        if (len > 6) return false;
        long w = 0;
        for (int i = len; i-- > 0;) w = w * 256 + (s[start + i] & 0xFF);
        return w == 28262L || w == 7628140L || w == 7632237L || w == 26217L || w == 1702063205L || w == 435610544247L
            || w == 7499622L || w == 28265L || w == 121437875889522L || w == 127970521019507L || w == 1819043171L
            || w == 1702195828L || w == 435728179558L || w == 1819047278L || w == 448345170285L || w == 500186443369L;
    }

    /** Two-byte operators as first + 256 * second. */
    static boolean punct2(int pair) {
        return pair == 15917 || pair == 15677 || pair == 15649 || pair == 15676 || pair == 15678 || pair == 9766
            || pair == 31868 || pair == 11822 || pair == 15659 || pair == 15661 || pair == 15658 || pair == 15663
            || pair == 14906 || pair == 15933;
    }

    /** Returns 0 and fills out[0..8], or 1 with the failing offset in out[0]. */
    static int lex(byte[] in, long[] out) {
        byte[] t = classes();
        int h = (int) 2166136261L;
        long tokens = 0;
        long[] counts = new long[8];
        int n = in.length, pos = 0;
        while (pos < n) {
            int c = in[pos] & 0xFF;
            int cls = t[c];
            int start = pos;
            int kind;
            if (cls == C_SPACE) { ++pos; continue; }
            if (c == '/' && pos + 1 < n && in[pos + 1] == '/') {
                while (pos < n && in[pos] != '\n') ++pos;
                kind = K_COMMENT;
            } else if (cls == C_ALPHA) {
                ++pos;
                while (pos < n && (t[in[pos] & 0xFF] & (C_ALPHA | C_DIGIT)) != 0) ++pos;
                kind = keyword(in, start, pos - start) ? K_KEYWORD : K_IDENT;
            } else if (cls == C_DIGIT) {
                kind = K_INT;
                while (pos < n && t[in[pos] & 0xFF] == C_DIGIT) ++pos;
                if (pos + 1 < n && in[pos] == '.' && t[in[pos + 1] & 0xFF] == C_DIGIT) {
                    pos += 2;
                    while (pos < n && t[in[pos] & 0xFF] == C_DIGIT) ++pos;
                    kind = K_FLOAT;
                }
                if (pos < n && (in[pos] | 32) == 'e') {
                    int q = pos + 1;
                    if (q < n && (in[q] == '+' || in[q] == '-')) ++q;
                    if (q < n && t[in[q] & 0xFF] == C_DIGIT) {
                        pos = q;
                        while (pos < n && t[in[pos] & 0xFF] == C_DIGIT) ++pos;
                        kind = K_FLOAT;
                    }
                }
                while (pos < n && (t[in[pos] & 0xFF] & (C_ALPHA | C_DIGIT)) != 0) ++pos;
            } else if (c == '"') {
                ++pos;
                for (;;) {
                    if (pos >= n || in[pos] == '\n') { out[0] = start; return 1; }
                    int d = in[pos++];
                    if (d == '"') break;
                    if (d == '\\') {
                        if (pos >= n || in[pos] == '\n') { out[0] = start; return 1; }
                        ++pos;
                    }
                }
                kind = K_STRING;
            } else {
                if (pos + 1 < n && punct2(c + 256 * (in[pos + 1] & 0xFF))) pos += 2;
                else if (cls == C_PUNCT) ++pos;
                else { out[0] = start; return 1; }
                kind = K_PUNCT;
            }
            ++tokens;
            ++counts[kind];
            h = (h ^ kind) * 16777619;
            h = (h ^ start) * 16777619;
            h = (h ^ (pos - start)) * 16777619;
        }
        out[0] = tokens;
        out[1] = Integer.toUnsignedLong(h);
        for (int k = 1; k <= 7; ++k) out[k + 1] = counts[k];
        return 0;
    }

    public static void main(String[] args) {
        if (args.length != 3) System.exit(2);
        int op = switch (args[0]) {
            case "nfa" -> 0;
            case "dfa" -> 1;
            case "lex" -> 2;
            default -> -1;
        };
        if (op < 0) System.exit(2);
        byte[] prog = null, input = null;
        try {
            if (op != 2) prog = Files.readAllBytes(Path.of(args[1]));
            input = Files.readAllBytes(Path.of(args[2]));
        } catch (IOException e) {
            System.exit(2);
        }
        long[] out = new long[9];
        int rc = 0;
        long start = System.nanoTime();
        try {
            if (op == 0) rxNfa(prog, input, out);
            else if (op == 1) rxDfa(prog, input, out);
            else rc = lex(input, out);
        } catch (Invalid e) {
            System.err.println(e.getMessage());
            System.exit(1);
        }
        long elapsed = System.nanoTime() - start;
        StringBuilder line = new StringBuilder();
        if (op < 2) {
            for (int i = 0; i < 4; ++i) line.append(out[i]).append(' ');
            line.append(elapsed);
        } else if (rc != 0) {
            line.append("error ").append(out[0]).append(' ').append(elapsed);
        } else {
            line.append("ok");
            for (long v : out) line.append(' ').append(v);
            line.append(' ').append(elapsed);
        }
        PrintStream stdout = System.out;
        stdout.print(line.append('\n'));
        stdout.flush();
        if (stdout.checkError()) System.exit(2);
    }
}
