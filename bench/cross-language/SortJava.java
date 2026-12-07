import java.io.BufferedReader;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;

public final class SortJava {
    static final class Seq {
        final boolean text;
        long[] numbers, numberBuffer;
        String[] strings, stringBuffer;
        Seq(boolean text, long[] numbers, String[] strings) {
            this.text = text;
            if (text) { this.strings = strings.clone(); stringBuffer = new String[strings.length]; }
            else { this.numbers = numbers.clone(); numberBuffer = new long[numbers.length]; }
        }
        int size() { return text ? strings.length : numbers.length; }
        int compare(int i, int j) { return text ? strings[i].compareTo(strings[j]) : Long.compare(numbers[i], numbers[j]); }
        int comparePivot(int i, long number, String string) {
            return text ? strings[i].compareTo(string) : Long.compare(numbers[i], number);
        }
        void exchange(int i, int j) {
            if (text) { String v = strings[i]; strings[i] = strings[j]; strings[j] = v; }
            else { long v = numbers[i]; numbers[i] = numbers[j]; numbers[j] = v; }
        }
        void toBuffer(int i, int j) { if (text) stringBuffer[j] = strings[i]; else numberBuffer[j] = numbers[i]; }
        void swapBuffers() {
            if (text) { String[] b = strings; strings = stringBuffer; stringBuffer = b; }
            else { long[] b = numbers; numbers = numberBuffer; numberBuffer = b; }
        }
        int digit(int i, int pass) {
            return text ? strings[i].charAt(9 - pass) : (int)(((numbers[i] + 2147483648L) >>> (pass * 8)) & 255);
        }
        int hash(int i) {
            int h = 0x811c9dc5;
            if (text) {
                for (int j = 0; j < strings[i].length(); j++) h = (h ^ strings[i].charAt(j)) * 16777619;
            } else {
                if (numbers[i] < -2147483648L || numbers[i] > 2147483647L)
                    throw new IllegalStateException("integer outside input range");
                long key = numbers[i] + 2147483648L;
                for (int j = 0; j < 4; j++) h = (h ^ (int)((key >>> (j * 8)) & 255)) * 16777619;
            }
            return h;
        }
    }
    static void quick(Seq a, int lo, int hi) {
        if (hi - lo < 2) return;
        int middle = lo + (hi - lo) / 2;
        long number = a.text ? 0 : a.numbers[middle];
        String string = a.text ? a.strings[middle] : null;
        int lt = lo, i = lo, gt = hi;
        while (i < gt) {
            int order = a.comparePivot(i, number, string);
            if (order < 0) { a.exchange(lt++, i++); }
            else if (order > 0) { --gt; a.exchange(i, gt); }
            else i++;
        }
        quick(a, lo, lt); quick(a, gt, hi);
    }
    static void mergeSort(Seq a) {
        int n = a.size();
        for (int width = 1; width < n; width *= 2) {
            for (int start = 0; start < n;) {
                int mid = Math.min(start + width, n), end = Math.min(mid + width, n);
                int left = start, right = mid, out = start;
                while (left < mid && right < end) {
                    if (a.compare(left, right) <= 0) a.toBuffer(left++, out++);
                    else a.toBuffer(right++, out++);
                }
                while (left < mid) a.toBuffer(left++, out++);
                while (right < end) a.toBuffer(right++, out++);
                start = end;
            }
            a.swapBuffers();
        }
    }
    static void sift(Seq a, int root, int end) {
        while (root * 2 + 1 < end) {
            int child = root * 2 + 1;
            if (child + 1 < end && a.compare(child, child + 1) < 0) child++;
            if (a.compare(root, child) >= 0) return;
            a.exchange(root, child); root = child;
        }
    }
    static void heapSort(Seq a) {
        for (int start = a.size() / 2; start > 0;) sift(a, --start, a.size());
        for (int end = a.size(); end > 1;) { --end; a.exchange(0, end); sift(a, 0, end); }
    }
    static void radixSort(Seq a) {
        int n = a.size();
        for (int pass = 0; pass < (a.text ? 10 : 4); pass++) {
            int[] count = new int[256];
            for (int i = 0; i < n; i++) count[a.digit(i, pass)]++;
            int pos = 0;
            for (int d = 0; d < count.length; d++) { int len = count[d]; count[d] = pos; pos += len; }
            for (int i = 0; i < n; i++) { int d = a.digit(i, pass); a.toBuffer(i, count[d]++); }
            a.swapBuffers();
        }
    }
    static void searches(Seq a, int[] answers) {
        int n = a.size();
        for (int q = 0; q < n; q++) {
            int index = (int)(((long)q * 7919) % n);
            long number = q % 2 == 0 && !a.text ? a.numbers[index] : 2147483648L;
            String string = q % 2 == 0 && a.text ? a.strings[index] : "~~~~~~~~~~";
            int lo = 0, hi = n;
            while (lo < hi) {
                int mid = lo + (hi - lo) / 2;
                if (a.comparePivot(mid, number, string) < 0) lo = mid + 1; else hi = mid;
            }
            answers[q] = lo;
        }
    }
    static void verify(Seq a, int[] answers, long expected) {
        int x = 0, sum = 0, n = a.size();
        for (int i = 0; i < n; i++) {
            if (i > 0 && a.compare(i - 1, i) > 0) throw new IllegalStateException("not sorted");
            int h = a.hash(i); x ^= h; sum += h;
            if (answers != null) {
                int answer = answers[i];
                if (i % 2 != 0) { if (answer != n) throw new IllegalStateException("missing key found"); }
                else {
                    int needle = (int)(((long)i * 7919) % n);
                    if (answer >= n || a.compare(answer, needle) != 0 || (answer > 0 && a.compare(answer - 1, needle) >= 0))
                        throw new IllegalStateException("invalid lower bound");
                }
            }
        }
        long actual = (Integer.toUnsignedLong(x) << 32) | Integer.toUnsignedLong(sum);
        if (actual != expected) throw new IllegalStateException("permutation mismatch");
    }
    public static void main(String[] args) throws Exception {
        if (args.length != 6) throw new IllegalArgumentException("kind algorithm input warmup samples checksum required");
        boolean text = args[0].equals("string");
        if (!text && !args[0].equals("i64")) throw new IllegalArgumentException("invalid kind");
        int warmup = Integer.parseInt(args[3]), samples = Integer.parseInt(args[4]);
        long expected = Long.parseUnsignedLong(args[5]);
        if (warmup < 0 || samples < 1) throw new IllegalArgumentException("invalid sample count");
        List<String> lines = new ArrayList<>();
        try (BufferedReader input = Files.newBufferedReader(Path.of(args[2]))) {
            String line; while ((line = input.readLine()) != null) lines.add(line);
        }
        if (lines.isEmpty()) throw new IllegalArgumentException("empty input");
        String[] strings = text ? lines.toArray(new String[0]) : null;
        long[] numbers = text ? null : new long[lines.size()];
        if (!text) for (int i = 0; i < numbers.length; i++) numbers[i] = Long.parseLong(lines.get(i));
        long[] times = new long[samples];
        for (int iteration = 0; iteration < warmup + samples; iteration++) {
            Seq a = new Seq(text, numbers, strings);
            int[] answers = args[1].equals("binary_search") ? new int[a.size()] : null;
            long start = System.nanoTime();
            switch (args[1]) {
                case "quicksort": quick(a, 0, a.size()); break;
                case "mergesort": mergeSort(a); break;
                case "heapsort": heapSort(a); break;
                case "radix": radixSort(a); break;
                case "binary_search": searches(a, answers); break;
                default: throw new IllegalArgumentException("unknown algorithm");
            }
            long elapsed = System.nanoTime() - start;
            verify(a, answers, expected);
            if (iteration >= warmup) times[iteration - warmup] = elapsed;
        }
        StringBuilder out = new StringBuilder("{\"checksum\":\"");
        out.append(Long.toUnsignedString(expected)).append("\",\"ns_per_step\":[");
        for (int i = 0; i < times.length; i++) { if (i != 0) out.append(','); out.append(times[i]); }
        System.out.println(out.append("]}"));
    }
}
