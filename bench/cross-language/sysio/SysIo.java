/* Java reference for the sysio benchmark; protocol in README.md. JDK only. */
import java.io.BufferedReader;
import java.io.IOException;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.StandardProtocolFamily;
import java.net.UnixDomainSocketAddress;
import java.nio.ByteBuffer;
import java.nio.channels.SelectionKey;
import java.nio.channels.Selector;
import java.nio.channels.ServerSocketChannel;
import java.nio.channels.SocketChannel;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayDeque;
import java.util.Iterator;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.ConcurrentLinkedQueue;
import java.util.concurrent.atomic.AtomicLong;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

public final class SysIo {
    private static final int CHUNK = 65536;
    private static final int PERIOD = 251;
    private static final int LINE_LIMIT = 1 << 20;
    /* type_hash of u8, identical in every agentlang program (DESIGN.md §8.7). */
    private static final String U8_TYPE_HASH = "72f1b3ffb15d9f65887dc400266e5d186b402d393038ad59b1a2004253c247fe";

    private static final BufferedReader STDIN =
        new BufferedReader(new InputStreamReader(System.in, StandardCharsets.ISO_8859_1));

    private SysIo() {}

    private static void die(String message) {
        System.err.println("sysio-java: " + message);
        System.err.flush();
        System.exit(1);
    }

    private static long parseU64(String s) {
        try {
            if (s.isEmpty() || s.charAt(0) == '+') throw new NumberFormatException();
            return Long.parseUnsignedLong(s);
        } catch (NumberFormatException e) {
            die("invalid number: " + s);
            return 0;
        }
    }

    /* ---- control channel ------------------------------------------------- */

    private static synchronized void say(String line) {
        System.out.print(line + "\n");
        System.out.flush();
    }

    private static String readCommand() {
        try {
            return STDIN.readLine();
        } catch (IOException e) {
            die("read stdin: " + e.getMessage());
            return null;
        }
    }

    private static void awaitGo() {
        say("READY");
        if (!"go".equals(readCommand())) die("expected go");
    }

    private static void awaitExit() {
        for (String line; (line = readCommand()) != null;)
            if (line.equals("exit")) return;
    }

    /* ---- children -------------------------------------------------------- */

    private static ProcessBuilder builder() {
        ProcessBuilder pb = new ProcessBuilder();
        pb.environment().clear();
        return pb; /* stdin, stdout and stderr are new pipes by default */
    }

    private static Process start(ProcessBuilder pb, String... argv) {
        pb.command(argv);
        try {
            return pb.start();
        } catch (IOException e) {
            die("start: " + e.getMessage());
            return null;
        }
    }

    private static void closeQuietly(java.io.Closeable c) {
        try {
            c.close();
        } catch (IOException e) {
            die("close: " + e.getMessage());
        }
    }

    /* Waits for the child, closes its pipes and returns its exit status. */
    private static int reap(Process p) {
        int code;
        for (;;) {
            try {
                code = p.waitFor();
                break;
            } catch (InterruptedException e) {
                /* retry */
            }
        }
        closeQuietly(p.getOutputStream());
        closeQuietly(p.getInputStream());
        closeQuietly(p.getErrorStream());
        return code;
    }

    private static void spawnMode(String path, long count, long inflight, long rounds) {
        if (inflight < 1 || inflight > 64) die("INFLIGHT must be 1..64");
        ProcessBuilder pb = builder();
        ArrayDeque<Process> queue = new ArrayDeque<>();
        ArrayDeque<Integer> expected = new ArrayDeque<>();
        StringBuilder json = new StringBuilder();
        awaitGo();
        for (long round = 0; round < rounds; ++round) {
            long exitSum = 0;
            long start = System.nanoTime();
            for (long i = 0; i < count || !queue.isEmpty();) {
                if (i < count && queue.size() < inflight) {
                    int code = (int) (i % PERIOD);
                    Process p = start(pb, path, "exit", Integer.toString(code));
                    closeQuietly(p.getOutputStream());
                    queue.addLast(p);
                    expected.addLast(code);
                    ++i;
                    continue;
                }
                Process p = queue.removeFirst();
                int want = expected.removeFirst();
                int code = reap(p);
                if (code != want) die("child exited " + code + ", expected " + want);
                exitSum += code;
            }
            long elapsed = System.nanoTime() - start;
            json.append(round != 0 ? "," : "").append("{\"count\":").append(Long.toUnsignedString(count))
                .append(",\"exit_sum\":").append(exitSum).append(",\"elapsed_ns\":").append(elapsed).append('}');
        }
        say("{\"rounds\":[" + json + "]}");
        awaitExit();
    }

    private static final Pattern SINK_REPLY = Pattern.compile("([0-9]+) ([0-9]+) ([0-9]+)\n");

    private static void pipeMode(String path, boolean writeSide, long bytes, long rounds) {
        byte[] buf = new byte[CHUNK + PERIOD];
        ProcessBuilder pb = builder();
        StringBuilder json = new StringBuilder();
        awaitGo();
        for (long round = 0; round < rounds; ++round) {
            long count = 0, s1 = 0, s2 = 0;
            long start = System.nanoTime();
            try {
                if (!writeSide) {
                    Process p = start(pb, path, "source", Long.toUnsignedString(bytes));
                    closeQuietly(p.getOutputStream());
                    InputStream out = p.getInputStream();
                    for (int r; (r = out.read(buf, 0, CHUNK)) >= 0;) {
                        for (int i = 0; i < r; ++i) {
                            s1 += buf[i] & 0xff;
                            s2 += s1;
                        }
                        count += r;
                    }
                    if (reap(p) != 0) die("source failed");
                } else {
                    for (int i = 0; i < buf.length; ++i) buf[i] = (byte) ((i * 167 + 13) % PERIOD);
                    Process p = start(pb, path, "sink");
                    OutputStream in = p.getOutputStream();
                    long sent = 0;
                    while (Long.compareUnsigned(sent, bytes) < 0) {
                        int n = Long.compareUnsigned(bytes - sent, CHUNK) < 0 ? (int) (bytes - sent) : CHUNK;
                        in.write(buf, (int) Long.remainderUnsigned(sent, PERIOD), n);
                        sent += n;
                    }
                    in.close();
                    byte[] line = new byte[128];
                    int have = 0;
                    InputStream out = p.getInputStream();
                    for (;;) {
                        if (have == line.length - 1) die("sink reply too long");
                        int r = out.read(line, have, line.length - 1 - have);
                        if (r < 0) break;
                        have += r;
                    }
                    Matcher m = SINK_REPLY.matcher(new String(line, 0, have, StandardCharsets.ISO_8859_1));
                    if (!m.matches()) die("bad sink reply");
                    count = Long.parseUnsignedLong(m.group(1));
                    s1 = Long.parseUnsignedLong(m.group(2));
                    s2 = Long.parseUnsignedLong(m.group(3));
                    if (reap(p) != 0) die("sink failed");
                }
            } catch (IOException e) {
                die((writeSide ? "write: " : "read: ") + e.getMessage());
            } catch (NumberFormatException e) {
                die("bad sink reply");
            }
            long elapsed = System.nanoTime() - start;
            json.append(round != 0 ? "," : "").append("{\"bytes\":").append(Long.toUnsignedString(count))
                .append(",\"s1\":").append(Long.toUnsignedString(s1))
                .append(",\"s2\":").append(Long.toUnsignedString(s2))
                .append(",\"elapsed_ns\":").append(elapsed).append('}');
        }
        say("{\"rounds\":[" + json + "]}");
        awaitExit();
    }

    /* ---- fan-in echo server ---------------------------------------------- */

    private static final String EOF_COMMAND = "\u0000eof";

    private static void fanin() throws IOException {
        Selector selector = Selector.open();
        ServerSocketChannel listener = ServerSocketChannel.open(StandardProtocolFamily.INET);
        listener.bind(new InetSocketAddress(InetAddress.getLoopbackAddress(), 0), 1024);
        listener.configureBlocking(false);
        listener.register(selector, SelectionKey.OP_ACCEPT);
        ConcurrentLinkedQueue<String> commands = new ConcurrentLinkedQueue<>();
        Thread control = new Thread(() -> {
            for (;;) {
                String line = readCommand();
                commands.add(line == null ? EOF_COMMAND : line);
                selector.wakeup();
                if (line == null) return;
            }
        }, "sysio-control");
        control.setDaemon(true);
        say("READY " + ((InetSocketAddress) listener.getLocalAddress()).getPort());
        control.start();
        long accepted = 0, echoed = 0;
        boolean open = true;
        while (open) {
            selector.select();
            for (Iterator<SelectionKey> it = selector.selectedKeys().iterator(); it.hasNext();) {
                SelectionKey key = it.next();
                it.remove();
                if (!key.isValid()) continue;
                if (key.channel() == listener) {
                    for (SocketChannel ch; (ch = listener.accept()) != null;) {
                        ch.configureBlocking(false);
                        ch.register(selector, SelectionKey.OP_READ, ByteBuffer.allocateDirect(CHUNK));
                        ++accepted;
                    }
                    continue;
                }
                SocketChannel ch = (SocketChannel) key.channel();
                ByteBuffer buf = (ByteBuffer) key.attachment();
                try {
                    if (key.interestOps() == SelectionKey.OP_WRITE) {
                        ch.write(buf);
                        if (!buf.hasRemaining()) {
                            buf.clear();
                            key.interestOps(SelectionKey.OP_READ);
                        }
                        continue;
                    }
                    int r = ch.read(buf);
                    if (r == 0) continue;
                    if (r < 0) {
                        ch.close();
                        continue;
                    }
                    echoed += r;
                    buf.flip();
                    ch.write(buf);
                    if (buf.hasRemaining()) key.interestOps(SelectionKey.OP_WRITE);
                    else buf.clear();
                } catch (IOException e) {
                    ch.close();
                }
            }
            for (String line; (line = commands.poll()) != null;) {
                if (line.equals("stats"))
                    say("{\"connections\":" + accepted + ",\"bytes\":" + echoed + "}");
                else if (line.equals("exit") || line.equals(EOF_COMMAND))
                    open = false;
                else
                    die("unknown command: " + line);
            }
        }
        for (SelectionKey key : selector.keys()) key.channel().close();
        selector.close();
        listener.close();
    }

    /* ---- minimal JSON request parsing ------------------------------------ */

    private static final int GENERIC = 0, REQUEST = 1, PARAMS = 2;

    private static final class Request {
        int idStart = -1, idLen, methodStart = -1, methodLen, pathStart = -1, pathLen;
        boolean v, hasParams;
    }

    private static final class Json {
        final byte[] b;
        int p;
        final int end;
        int strStart, strLen; /* raw span of the last string, quotes included */

        Json(byte[] b, int start, int end) {
            this.b = b;
            this.p = start;
            this.end = end;
        }

        void ws() {
            while (p < end && (b[p] == ' ' || b[p] == '\t' || b[p] == '\r' || b[p] == '\n')) ++p;
        }

        private static boolean isHex(byte c) {
            return (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F');
        }

        boolean string() {
            ws();
            if (p >= end || b[p] != '"') return false;
            int s = p++;
            while (p < end && b[p] != '"') {
                if ((b[p] & 0xff) < 0x20) return false;
                if (b[p] == '\\') {
                    if (++p >= end) return false;
                    if (b[p] == 'u') {
                        for (int k = 0; k < 4; ++k)
                            if (++p >= end || !isHex(b[p])) return false;
                    } else if ("\"\\/bfnrt".indexOf(b[p]) < 0) {
                        return false;
                    }
                }
                ++p;
            }
            if (p >= end) return false;
            ++p;
            strStart = s;
            strLen = p - s;
            return true;
        }

        boolean literal(String word) {
            if (end - p < word.length()) return false;
            for (int i = 0; i < word.length(); ++i)
                if (b[p + i] != word.charAt(i)) return false;
            p += word.length();
            return true;
        }

        boolean value(int depth) {
            ws();
            if (p >= end || depth > 32) return false;
            switch (b[p]) {
            case '{':
                return object(depth, GENERIC, null);
            case '"':
                return string();
            case '[':
                ++p;
                ws();
                if (p < end && b[p] == ']') {
                    ++p;
                    return true;
                }
                for (;;) {
                    if (!value(depth + 1)) return false;
                    ws();
                    if (p < end && b[p] == ',') {
                        ++p;
                        continue;
                    }
                    if (p < end && b[p] == ']') {
                        ++p;
                        return true;
                    }
                    return false;
                }
            case 't':
                return literal("true");
            case 'f':
                return literal("false");
            case 'n':
                return literal("null");
            default: {
                int start = p;
                if (b[p] == '-') ++p;
                if (p >= end || b[p] < '0' || b[p] > '9') return false;
                while (p < end && "0123456789.eE+-".indexOf(b[p]) >= 0) ++p;
                return p > start;
            }
            }
        }

        boolean object(int depth, int kind, Request r) {
            ws();
            if (depth > 32 || p >= end || b[p] != '{') return false;
            ++p;
            ws();
            if (p < end && b[p] == '}') {
                ++p;
                return true;
            }
            for (;;) {
                if (!string()) return false;
                int keyStart = strStart, keyLen = strLen;
                ws();
                if (p >= end || b[p++] != ':') return false;
                boolean ok;
                if (kind == REQUEST) ok = requestMember(r, keyStart, keyLen);
                else if (kind == PARAMS) ok = paramsMember(r, keyStart, keyLen);
                else ok = value(depth + 1);
                if (!ok) return false;
                ws();
                if (p < end && b[p] == ',') {
                    ++p;
                    continue;
                }
                if (p < end && b[p] == '}') {
                    ++p;
                    return true;
                }
                return false;
            }
        }

        /* Compares a raw key span (with quotes) with a plain ASCII name. */
        boolean keyIs(int start, int len, String name) {
            if (len != name.length() + 2) return false;
            for (int i = 0; i < name.length(); ++i)
                if (b[start + 1 + i] != name.charAt(i)) return false;
            return true;
        }

        boolean paramsMember(Request r, int keyStart, int keyLen) {
            if (keyIs(keyStart, keyLen, "path")) {
                if (!string()) return false;
                r.pathStart = strStart;
                r.pathLen = strLen;
                return true;
            }
            return value(2);
        }

        boolean requestMember(Request r, int keyStart, int keyLen) {
            if (keyIs(keyStart, keyLen, "id")) {
                if (!string()) return false;
                r.idStart = strStart;
                r.idLen = strLen;
                return true;
            }
            if (keyIs(keyStart, keyLen, "method")) {
                if (!string()) return false;
                r.methodStart = strStart;
                r.methodLen = strLen;
                return true;
            }
            if (keyIs(keyStart, keyLen, "params")) {
                r.hasParams = true;
                return object(1, PARAMS, r);
            }
            if (keyIs(keyStart, keyLen, "v")) {
                ws();
                int start = p;
                if (!value(1)) return false;
                r.v = p - start == 1 && b[start] == '1';
                return true;
            }
            return value(1);
        }

        boolean spanIs(int start, int len, String text) {
            return start >= 0 && keyIs(start, len, text.substring(1, text.length() - 1));
        }
    }

    /* ---- Unix NDJSON RPC server ------------------------------------------ */

    private static final class Out {
        byte[] b = new byte[4096];
        int n;

        void add(byte[] src, int off, int len) {
            if (n + len > b.length) {
                int cap = b.length * 2;
                while (cap < n + len) cap *= 2;
                b = java.util.Arrays.copyOf(b, cap);
            }
            System.arraycopy(src, off, b, n, len);
            n += len;
        }

        void add(String ascii) {
            byte[] bytes = ascii.getBytes(StandardCharsets.ISO_8859_1);
            add(bytes, 0, bytes.length);
        }
    }

    private static final AtomicLong REQUESTS = new AtomicLong();
    private static final String PID = Long.toString(ProcessHandle.current().pid());

    private static void respond(byte[] line, int start, int end, Out out) {
        Request r = new Request();
        Json j = new Json(line, start, end);
        boolean ok = j.object(0, REQUEST, r);
        j.ws();
        REQUESTS.incrementAndGet();
        if (!ok || j.p != j.end || r.idStart < 0 || r.methodStart < 0 || !r.v || !r.hasParams) {
            out.add("{\"v\":1,\"id\":null,\"ok\":false,\"error\":{\"code\":\"E_BAD_REQUEST\",\"message\":\"invalid request\"}}\n");
            return;
        }
        out.add("{\"v\":1,\"id\":");
        out.add(line, r.idStart, r.idLen);
        if (j.spanIs(r.methodStart, r.methodLen, "\"ping\"")) {
            out.add(",\"ok\":true,\"result\":{\"pid\":" + PID + ",\"cell_name\":\"sysio\","
                    + "\"status\":\"running\",\"step_running_ms\":0,\"queued\":0}}\n");
        } else if (j.spanIs(r.methodStart, r.methodLen, "\"state\"")) {
            if (j.spanIs(r.pathStart, r.pathLen, "\"mode\""))
                out.add(",\"ok\":true,\"result\":{\"type\":\"u8\",\"type_hash\":\"" + U8_TYPE_HASH
                        + "\",\"value\":4,\"truncated\":false}}\n");
            else
                out.add(",\"ok\":false,\"error\":{\"code\":\"E_PATH_INVALID\",\"message\":\"unknown path\"}}\n");
        } else {
            out.add(",\"ok\":false,\"error\":{\"code\":\"E_UNKNOWN_METHOD\",\"message\":\"unknown method\"}}\n");
        }
    }

    private static void serve(SocketChannel ch, Set<SocketChannel> conns) {
        try {
            ByteBuffer rd = ByteBuffer.allocateDirect(CHUNK);
            byte[] in = new byte[CHUNK];
            int inLen = 0;
            Out out = new Out();
            for (;;) {
                rd.clear();
                rd.limit(Math.min(CHUNK, LINE_LIMIT + 1 - inLen));
                int r = ch.read(rd);
                if (r < 0) return;
                if (inLen + r > in.length) in = java.util.Arrays.copyOf(in, Math.min(LINE_LIMIT + 1, in.length * 2));
                rd.flip();
                rd.get(in, inLen, r);
                int scanFrom = inLen, start = 0;
                inLen += r;
                for (int i = scanFrom; i < inLen; ++i) {
                    if (in[i] == '\n') {
                        respond(in, start, i, out);
                        start = i + 1;
                    }
                }
                System.arraycopy(in, start, in, 0, inLen - start);
                inLen -= start;
                if (inLen > LINE_LIMIT) return;
                if (out.n > 0) { /* answer before reading more */
                    ByteBuffer w = ByteBuffer.wrap(out.b, 0, out.n);
                    while (w.hasRemaining()) ch.write(w);
                    out.n = 0;
                }
            }
        } catch (IOException e) {
            /* the peer failed or the server is closing: drop the connection */
        } finally {
            conns.remove(ch);
            try {
                ch.close();
            } catch (IOException e) {
                /* already gone */
            }
        }
    }

    private static volatile boolean closing;

    private static void rpc(String path) throws IOException {
        Path socketPath = Path.of(path);
        ServerSocketChannel listener = ServerSocketChannel.open(StandardProtocolFamily.UNIX);
        listener.bind(UnixDomainSocketAddress.of(socketPath), 1024);
        Set<SocketChannel> conns = ConcurrentHashMap.newKeySet();
        Thread acceptor = new Thread(() -> {
            for (;;) {
                SocketChannel ch;
                try {
                    ch = listener.accept();
                } catch (IOException e) {
                    if (closing) return;
                    die("accept: " + e.getMessage());
                    return;
                }
                conns.add(ch);
                if (closing) {
                    conns.remove(ch);
                    try {
                        ch.close();
                    } catch (IOException e) {
                        /* closing anyway */
                    }
                    return;
                }
                Thread t = new Thread(() -> serve(ch, conns), "sysio-rpc-conn");
                t.setDaemon(true);
                t.start();
            }
        }, "sysio-rpc-accept");
        acceptor.setDaemon(true);
        acceptor.start();
        say("READY");
        for (String line; (line = readCommand()) != null;) {
            if (line.equals("stats")) say("{\"requests\":" + REQUESTS.get() + "}");
            else if (line.equals("exit")) break;
            else die("unknown command: " + line);
        }
        closing = true;
        listener.close();
        for (SocketChannel ch : conns) ch.close();
        Files.deleteIfExists(socketPath);
    }

    public static void main(String[] args) throws IOException {
        if (args.length == 5 && args[0].equals("spawn"))
            spawnMode(args[1], parseU64(args[2]), parseU64(args[3]), parseU64(args[4]));
        else if (args.length == 4 && args[0].equals("pipe-read"))
            pipeMode(args[1], false, parseU64(args[2]), parseU64(args[3]));
        else if (args.length == 4 && args[0].equals("pipe-write"))
            pipeMode(args[1], true, parseU64(args[2]), parseU64(args[3]));
        else if (args.length == 1 && args[0].equals("fanin"))
            fanin();
        else if (args.length == 2 && args[0].equals("rpc"))
            rpc(args[1]);
        else {
            System.err.println("usage: SysIo spawn CHILD COUNT INFLIGHT ROUNDS | pipe-read CHILD BYTES ROUNDS |"
                               + " pipe-write CHILD BYTES ROUNDS | fanin | rpc SOCKET");
            System.exit(2);
        }
        System.out.flush();
        System.exit(0);
    }
}
