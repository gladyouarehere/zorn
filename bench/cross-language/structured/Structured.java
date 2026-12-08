import java.lang.management.ManagementFactory;
import com.sun.management.HotSpotDiagnosticMXBean;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Arrays;
import jdk.jfr.Recording;
import jdk.jfr.consumer.RecordingFile;

public final class Structured {
    static final class Node {
        final String text;
        final ArrayList<Node> children;
        Node(String text) { this.text = text; children = null; }
        Node() { text = null; children = new ArrayList<>(); }
    }
    static final class Parser {
        final String data; final int format; int pos;
        Parser(String data, int format) { this.data = data; this.format = format; }
        boolean starts(String token) { return data.startsWith(token, pos); }
        void eat(String token) { if (!starts(token)) throw new IllegalArgumentException("unexpected token"); pos += token.length(); }
        void ws() { while (pos < data.length() && " \t\r\n".indexOf(data.charAt(pos)) >= 0) pos++; }
        Node text() {
            boolean xml = format == 2; eat(xml ? "<string>" : "\"");
            StringBuilder out = new StringBuilder();
            for (;;) {
                if (pos == data.length()) throw new IllegalArgumentException("unterminated string");
                char c = data.charAt(pos++);
                if (xml && c == '<') { pos--; eat("</string>"); break; }
                if (!xml && c == '"') break;
                if (xml && c == '&') {
                    if (starts("amp;")) { eat("amp;"); c = '&'; }
                    else if (starts("lt;")) { eat("lt;"); c = '<'; }
                    else if (starts("gt;")) { eat("gt;"); c = '>'; }
                    else if (starts("quot;")) { eat("quot;"); c = '"'; }
                    else if (starts("apos;")) { eat("apos;"); c = '\''; }
                    else throw new IllegalArgumentException("entity");
                } else if (!xml && c == '\\') {
                    if (pos == data.length()) throw new IllegalArgumentException("escape");
                    c = switch (data.charAt(pos++)) {
                        case 'n' -> '\n'; case 't' -> '\t'; case 'r' -> '\r';
                        case '"' -> '"'; case '\\' -> '\\'; default -> throw new IllegalArgumentException("escape");
                    };
                } else if (!(c >= 32 && c < 127) && !(xml && "\t\r\n".indexOf(c) >= 0)) {
                    throw new IllegalArgumentException("character");
                }
                out.append(c);
            }
            return new Node(out.toString());
        }
        Node value() {
            ws(); if (pos == data.length()) throw new IllegalArgumentException("missing value");
            boolean xml = format == 2, sexp = format == 3;
            String open = xml ? "<array>" : sexp ? "(" : "[";
            String close = xml ? "</array>" : sexp ? ")" : "]";
            if (!starts(open)) return text();
            eat(open); Node result = new Node();
            for (;;) {
                int before = pos;
                ws(); if (starts(close)) { eat(close); return result; }
                if (!result.children.isEmpty() && sexp && before == pos) throw new IllegalArgumentException("missing separator");
                if (!result.children.isEmpty() && !xml && !sexp) eat(",");
                result.children.add(value());
            }
        }
        Node parse() {
            ws(); if (format == 0) { eat("value"); ws(); eat("="); }
            Node root = value(); ws(); if (pos != data.length()) throw new IllegalArgumentException("trailing input");
            return root;
        }
    }
    static Node kernelParse(String data, int format) { return new Parser(data, format).parse(); }
    static void write(Node node, int format, StringBuilder out) {
        if (node.text != null) {
            out.append(format == 2 ? "<string>" : "\"");
            for (int i = 0; i < node.text.length(); i++) {
                char c = node.text.charAt(i);
                if (format == 2 && c == '&') out.append("&amp;");
                else if (format == 2 && c == '<') out.append("&lt;");
                else if (format == 2 && c == '>') out.append("&gt;");
                else if (format != 2 && c == '"') out.append("\\\"");
                else if (format != 2 && c == '\\') out.append("\\\\");
                else if (format != 2 && c == '\n') out.append("\\n");
                else if (format != 2 && c == '\t') out.append("\\t");
                else if (format != 2 && c == '\r') out.append("\\r");
                else out.append(c);
            }
            out.append(format == 2 ? "</string>" : "\"");
        } else {
            out.append(format == 2 ? "<array>" : format == 3 ? "(" : "[");
            for (int i = 0; i < node.children.size(); i++) {
                if (i > 0) out.append(format == 2 ? "" : format == 3 ? " " : ",");
                write(node.children.get(i), format, out);
            }
            out.append(format == 2 ? "</array>" : format == 3 ? ")" : "]");
        }
    }
    static byte[] kernelSerialize(Node root, int format) {
        StringBuilder out = new StringBuilder(); if (format == 0) out.append("value=");
        write(root, format, out); out.append('\n'); return out.toString().getBytes(StandardCharsets.US_ASCII);
    }
    static long profile(String method, Runnable action) throws Exception {
        if (Boolean.parseBoolean(ManagementFactory.getPlatformMXBean(HotSpotDiagnosticMXBean.class)
                                 .getVMOption("UseTLAB").getValue())) throw new IllegalStateException("requires -XX:-UseTLAB");
        Path file = Files.createTempFile("zorn-structured-allocation-", ".jfr");
        long thread = Thread.currentThread().threadId();
        try {
            try (Recording recording = new Recording()) {
                recording.enable("jdk.ObjectAllocationOutsideTLAB").withStackTrace(); recording.start();
                action.run(); recording.stop(); recording.dump(file);
            }
            long count = 0;
            try (RecordingFile events = new RecordingFile(file)) {
                while (events.hasMoreEvents()) {
                    var event = events.readEvent();
                    if (!event.getEventType().getName().equals("jdk.ObjectAllocationOutsideTLAB") ||
                        event.getThread() == null || event.getThread().getJavaThreadId() != thread || event.getStackTrace() == null) continue;
                    for (var frame : event.getStackTrace().getFrames()) {
                        if (frame.getMethod().getType().getName().equals("Structured") && frame.getMethod().getName().equals(method)) {
                            count++; break;
                        }
                    }
                }
            }
            return count;
        } finally { Files.deleteIfExists(file); }
    }
    public static void main(String[] args) throws Exception {
        if (args.length != 4) throw new IllegalArgumentException("usage");
        byte[] bytes = Files.readAllBytes(Path.of(args[0]));
        // Preserve the byte values; parsing rejects non-ASCII characters.
        String data = new String(bytes, StandardCharsets.ISO_8859_1);
        int format = Integer.parseInt(args[1]); if (format < 0 || format > 3) throw new IllegalArgumentException("format");
        com.sun.management.ThreadMXBean memory = (com.sun.management.ThreadMXBean) ManagementFactory.getThreadMXBean();
        if (!memory.isThreadAllocatedMemorySupported()) throw new IllegalStateException("thread allocation bytes unavailable");
        memory.setThreadAllocatedMemoryEnabled(true); long thread = Thread.currentThread().threadId();
        long before = memory.getThreadAllocatedBytes(thread), start = System.nanoTime();
        Node root = kernelParse(data, format); long parseNS = System.nanoTime() - start;
        long parseBytes = memory.getThreadAllocatedBytes(thread) - before;
        before = memory.getThreadAllocatedBytes(thread); start = System.nanoTime();
        byte[] result = kernelSerialize(root, format); long serializeNS = System.nanoTime() - start;
        long serializeBytes = memory.getThreadAllocatedBytes(thread) - before;
        byte[] ast = kernelSerialize(root, 3); Files.write(Path.of(args[2]), result); Files.write(Path.of(args[3]), ast);
        String parseCount = "null", serializeCount = "null";
        if ("1".equals(System.getenv("STRUCT_PROFILE"))) {
            long pc = profile("kernelParse", () -> {
                if (!Arrays.equals(kernelSerialize(kernelParse(data, format), 3), ast)) throw new IllegalStateException("profile parse differs");
            });
            long sc = profile("kernelSerialize", () -> {
                if (!Arrays.equals(kernelSerialize(root, format), result)) throw new IllegalStateException("profile serialize differs");
            });
            parseCount = Long.toString(pc); serializeCount = Long.toString(sc);
        }
        System.out.printf("{\"parse_ns\":%d,\"serialize_ns\":%d,\"parse_allocations\":%s,\"serialize_allocations\":%s,\"parse_allocated_bytes\":%d,\"serialize_allocated_bytes\":%d}%n",
                          parseNS, serializeNS, parseCount, serializeCount, parseBytes, serializeBytes);
    }
}
