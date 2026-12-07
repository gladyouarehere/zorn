import java.io.BufferedOutputStream;
import java.io.OutputStream;
import java.nio.ByteBuffer;
import java.nio.charset.CodingErrorAction;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.HashMap;

public final class Count {
    private static boolean whitespace(int c) {
        return (c >= 9 && c <= 13) || c == 32 || c == 0x85 || c == 0xa0 ||
               c == 0x1680 || (c >= 0x2000 && c <= 0x200a) ||
               c == 0x2028 || c == 0x2029 || c == 0x202f || c == 0x205f || c == 0x3000;
    }
    private static int scalarOrder(String a, String b) {
        int i = 0, j = 0;
        while (i < a.length() && j < b.length()) {
            int x = a.codePointAt(i), y = b.codePointAt(j);
            if (x != y) return Integer.compare(x, y);
            i += Character.charCount(x); j += Character.charCount(y);
        }
        return Integer.compare(a.length() - i, b.length() - j);
    }
    public static void main(String[] args) throws Exception {
        if (args.length != 1) throw new IllegalArgumentException("expected input path");
        var out = new BufferedOutputStream(System.out);
        count(Path.of(args[0]), out);
        out.flush();
    }

    static void count(Path path, OutputStream out) throws Exception {
        var decoder = StandardCharsets.UTF_8.newDecoder().onMalformedInput(CodingErrorAction.REPORT)
            .onUnmappableCharacter(CodingErrorAction.REPORT);
        String text = decoder.decode(ByteBuffer.wrap(Files.readAllBytes(path))).toString();
        var counts = new HashMap<String, Long>();
        int start = 0;
        for (int i = 0; i < text.length();) {
            int c = text.codePointAt(i), next = i + Character.charCount(c);
            if (whitespace(c)) {
                if (i > start) counts.merge(text.substring(start, i), 1L, Long::sum);
                start = next;
            }
            i = next;
        }
        if (text.length() > start) counts.merge(text.substring(start), 1L, Long::sum);
        var keys = new ArrayList<>(counts.keySet());
        keys.sort(Count::scalarOrder);
        for (String word : keys) out.write((word + "\t" + counts.get(word) + "\n").getBytes(StandardCharsets.UTF_8));
    }
}
