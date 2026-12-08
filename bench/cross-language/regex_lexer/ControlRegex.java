// java.util.regex control (README.md): counts the lines that contain a match.
// usage: PATTERN INPUT
import java.io.IOException;
import java.io.PrintStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

public final class ControlRegex {
    public static void main(String[] args) {
        if (args.length != 2) System.exit(2);
        byte[] pattern = null, in = null;
        try {
            pattern = Files.readAllBytes(Path.of(args[0]));
            in = Files.readAllBytes(Path.of(args[1]));
        } catch (IOException e) {
            System.exit(2);
        }
        String source = new String(pattern, StandardCharsets.ISO_8859_1);
        long start = System.nanoTime();
        Matcher matcher = Pattern.compile(source).matcher("");
        long lines = 0, matched = 0, linesum = 0;
        int n = in.length;
        for (int pos = 0; pos < n;) {
            int end = pos;
            while (end < n && in[end] != '\n') ++end;
            ++lines;
            if (matcher.reset(new String(in, pos, end - pos, StandardCharsets.ISO_8859_1)).find()) {
                ++matched;
                linesum += lines;
            }
            pos = end + 1;
        }
        long elapsed = System.nanoTime() - start;
        PrintStream stdout = System.out;
        stdout.print(lines + " " + matched + " " + linesum + " 0 " + elapsed + "\n");
        stdout.flush();
        if (stdout.checkError()) System.exit(2);
    }
}
