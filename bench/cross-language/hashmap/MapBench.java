import java.util.HashMap;
import java.util.Map;

public final class MapBench {
    static long fingerprint(Map<String, Long> map) {
        int sum = 0;
        for (Map.Entry<String, Long> item : map.entrySet()) {
            int hash = 0x811c9dc5;
            String key = item.getKey();
            for (int i = 0; i < key.length(); i++) hash = (hash ^ key.charAt(i)) * 16777619;
            sum += hash ^ item.getValue().intValue();
        }
        return Integer.toUnsignedLong(sum);
    }

    public static void main(String[] args) {
        if (args.length != 2) throw new IllegalArgumentException("expected n and operation");
        int n = Integer.parseInt(args[0]), op = Integer.parseInt(args[1]);
        if (n <= 0 || n >= 1000000 || op < 0 || op > 8) throw new IllegalArgumentException("invalid input");
        String[] keys = new String[n * 2];
        char[] chars = new char[8];
        String hex = "0123456789abcdef";
        for (int i = 0; i < keys.length; i++) {
            for (int j = 0; j < 8; j++) chars[j] = hex.charAt((i >>> ((7 - j) * 4)) & 15);
            keys[i] = new String(chars);
        }
        int bands = 0;
        for (int bound = 1; bound <= n; bound *= 2) bands++;
        int random = 1;
        int[] ranks = new int[(n + 1) / 2];
        for (int i = 0; i < ranks.length; i++) {
            random = random * 1664525 + 1013904223;
            int band = (int)((Integer.toUnsignedLong(random) >> 8) % bands);
            random = random * 1664525 + 1013904223;
            int width = 1 << band;
            ranks[i] = (int)((width - 1 + (Integer.toUnsignedLong(random) >> 8) % width) % n);
        }
        HashMap<String, Long> map = new HashMap<>();
        if (op != 0 && op != 8) for (int i = 0; i < n; i++) map.put(keys[i], (long)i + 1);
        int result = 0;
        long start = System.nanoTime();
        switch (op) {
        case 0: case 8:
            if (op == 8) map = new HashMap<>((int)((long)n * 4 / 3 + 1));
            for (int i = 0; i < n; i++) { map.put(keys[i], (long)i + 1); result++; }
            break;
        case 1:
            for (int i = 0; i < n; i++) result += map.get(keys[i]);
            break;
        case 2:
            for (int i = 0; i < n; i++) if (!map.containsKey(keys[n + i])) result++;
            break;
        case 3:
            for (int i = 0; i < n; i++) {
                int rank = ranks[i / 2];
                if (i % 2 == 0) result += map.get(keys[rank]);
                else if (!map.containsKey(keys[n + rank])) result++;
            }
            break;
        case 4:
            for (int i = 0; i < n; i++) { long value = map.get(keys[i]) + 1; map.put(keys[i], value); result += value; }
            break;
        case 5:
            for (int i = 0; i < n; i++) {
                if (map.remove(keys[i]) == null || map.put(keys[i], (long)i + 2) != null) throw new IllegalStateException("churn");
                result++;
            }
            break;
        case 6:
            for (int i = 0; i < n; i++) if (map.remove(keys[i]) != null) result++;
            break;
        case 7: result = (int)fingerprint(map); break;
        default: throw new IllegalStateException();
        }
        long ns = System.nanoTime() - start;
        if (map.size() != (op == 6 ? 0 : n)) throw new IllegalStateException("incorrect size");
        System.out.printf("{\"result\":%d,\"fingerprint\":%d,\"ns\":%d}%n", Integer.toUnsignedLong(result), fingerprint(map), ns);
    }
}
