import java.io.ByteArrayOutputStream;
import java.nio.ByteBuffer;
import java.nio.charset.CharacterCodingException;
import java.nio.charset.CodingErrorAction;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashMap;
import java.util.Locale;
import java.util.regex.Pattern;

public final class Stream {
    private static final String TOKEN = "[!#$%&'*+.\u0060^_|~0-9A-Za-z-]+";
    private static final Pattern REQUEST = Pattern.compile("(" + TOKEN + ") (/[!-~]*) HTTP/1\\.([01])");
    private static final Pattern HEADER = Pattern.compile("(" + TOKEN + "):([\\t -~]*)");

    private static boolean whitespace(int c) {
        return (c >= 9 && c <= 13) || c == 32 || c == 0x85 || c == 0xa0 ||
               c == 0x1680 || (c >= 0x2000 && c <= 0x200a) ||
               c == 0x2028 || c == 0x2029 || c == 0x202f || c == 0x205f || c == 0x3000;
    }

    private record Entry(byte[] word, long count) {}

    private static byte[] words(byte[] data) throws CharacterCodingException {
        var decoder = StandardCharsets.UTF_8.newDecoder().onMalformedInput(CodingErrorAction.REPORT)
            .onUnmappableCharacter(CodingErrorAction.REPORT);
        String text = decoder.decode(ByteBuffer.wrap(data)).toString();
        var counts = new HashMap<String, Long>();
        int start = 0, at = 0;
        while (at < text.length()) {
            int c = text.codePointAt(at), next = at + Character.charCount(c);
            if (whitespace(c)) {
                if (start < at) counts.merge(text.substring(start, at), 1L, Long::sum);
                start = next;
            }
            at = next;
        }
        if (start < at) counts.merge(text.substring(start), 1L, Long::sum);
        var entries = new ArrayList<Entry>();
        counts.forEach((word, count) -> entries.add(new Entry(word.getBytes(StandardCharsets.UTF_8), count)));
        entries.sort((a, b) -> Arrays.compareUnsigned(a.word(), b.word()));
        var out = new ByteArrayOutputStream();
        for (Entry entry : entries) {
            out.writeBytes(entry.word());
            out.writeBytes(("\t" + entry.count() + "\n").getBytes(StandardCharsets.US_ASCII));
        }
        return out.toByteArray();
    }

    private static String request(byte[] data, int at, int width) {
        String[] lines = new String(data, at, width, StandardCharsets.ISO_8859_1).split("\r\n", -1);
        var start = REQUEST.matcher(lines[0]);
        if (!start.matches() || lines.length < 3 ||
            !lines[lines.length - 1].isEmpty() || !lines[lines.length - 2].isEmpty()) return "I\n";
        boolean host = false;
        for (int i = 1; i < lines.length - 2; i++) {
            var match = HEADER.matcher(lines[i]);
            if (!match.matches()) return "I\n";
            String name = match.group(1).toLowerCase(Locale.ROOT);
            if (name.equals("content-length") || name.equals("transfer-encoding")) return "I\n";
            if (name.equals("host")) {
                if (host || match.group(2).isBlank()) return "I\n";
                host = true;
            }
        }
        if (start.group(3).equals("1") && !host) return "I\n";
        return (start.group(1).equals("GET") ? "G\t" : "O\t") + start.group(2) + "\n";
    }

    private static byte[] http(byte[] data) {
        var out = new ByteArrayOutputStream();
        for (int at = 0; at < data.length;) {
            if (data.length - at < 2) throw new IllegalArgumentException("truncated frame length");
            int width = (data[at] & 255) | ((data[at + 1] & 255) << 8);
            at += 2;
            if (width > data.length - at) throw new IllegalArgumentException("truncated frame payload");
            String result = width > 8192 ? "L\n" : request(data, at, width);
            out.writeBytes(result.getBytes(StandardCharsets.US_ASCII));
            at += width;
        }
        return out.toByteArray();
    }

    public static void main(String[] args) throws Exception {
        byte[] data = Files.readAllBytes(Path.of(args[1]));
        int iterations = Integer.parseInt(args[2]);
        for (int i = 0; i < iterations; i++) {
            long start = System.nanoTime();
            byte[] output;
            try {
                output = args[0].equals("words") ? words(data) : http(data);
            } catch (CharacterCodingException | IllegalArgumentException e) {
                System.exit(3);
                return;
            }
            long elapsed = System.nanoTime() - start;
            System.out.write(output);
            System.err.println(elapsed);
        }
        if (System.out.checkError()) System.exit(2);
    }
}
