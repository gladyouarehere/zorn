using System.Diagnostics;
using System.Globalization;
using System.Runtime.CompilerServices;
using Benchmarks;

// AWFY kernels are from commit 715573ac44d59a449eea593ceb3709fcb6b0cbf1;
// only their member visibility was changed to expose runtime inputs and results.
internal static class Program
{
    static int Integer(string text)
    {
        if (!int.TryParse(text, NumberStyles.AllowLeadingSign, CultureInfo.InvariantCulture, out int value) ||
            value.ToString(CultureInfo.InvariantCulture) != text)
            throw new ArgumentException("invalid integer: " + text);
        return value;
    }

    static int BoardChecksum(int[] board, int n)
    {
        int columns = 0, maxs = 0, mins = 0, sum = 0;
        for (int row = 0; row < n; row++)
        {
            int col = board[row];
            if (col < 0 || col >= n) throw new InvalidOperationException("invalid queen board");
            int c = 1 << col, max = 1 << (row + col), min = 1 << (row + n - 1 - col);
            if ((columns & c) != 0 || (maxs & max) != 0 || (mins & min) != 0)
                throw new InvalidOperationException("invalid queen board");
            columns |= c; maxs |= max; mins |= min;
            sum += (row + 1) * (col + 1);
        }
        return sum;
    }

    sealed class MatchedQueens(int n)
    {
        readonly bool[] rows = new bool[n], maxs = new bool[2 * n], mins = new bool[2 * n];
        readonly int[] board = new int[n];

        bool Place(int col)
        {
            for (int row = 0; row < n; row++)
            {
                int max = col + row, min = col + n - 1 - row;
                if (!rows[row] && !maxs[max] && !mins[min])
                {
                    board[row] = col;
                    rows[row] = maxs[max] = mins[min] = true;
                    if (col + 1 == n || Place(col + 1)) return true;
                    rows[row] = maxs[max] = mins[min] = false;
                }
            }
            return false;
        }

        public (int, int) Run()
        {
            int sum = 0;
            for (int i = 0; i < 10; i++)
            {
                Array.Clear(rows); Array.Clear(maxs); Array.Clear(mins);
                Array.Fill(board, -1);
                if (!Place(0)) return (0, sum);
                sum += BoardChecksum(board, n);
            }
            return (1, sum);
        }
    }

    static bool Stable(List<long> times)
    {
        int count = times.Count;
        if (count < 150 || count % 50 != 0) return false;
        double min = double.MaxValue, max = 0;
        for (int start = count - 150; start < count; start += 50)
        {
            long[] window = times.GetRange(start, 50).ToArray();
            Array.Sort(window);
            double median = (window[24] / 2.0) + (window[25] / 2.0);
            min = Math.Min(min, median); max = Math.Max(max, median);
        }
        return max <= min * 1.10;
    }

    static int Main(string[] args)
    {
        try { Run(args); return 0; }
        catch (Exception ex) { Console.Error.WriteLine(ex.Message); return 1; }
    }

    static void Run(string[] args)
    {
        if (args.Length != 6 && (args.Length != 7 || args[6] != "--verify-only"))
            throw new ArgumentException("expected NAME VARIANT SIZE EXPECTED WARMUP SAMPLES [--verify-only]");
        string name = args[0], variant = args[1];
        int size = Integer(args[2]), expected = Integer(args[3]), warmupCap = Integer(args[4]), samples = Integer(args[5]);
        int limit = name switch { "sieve" => 32 * 1024 * 1024, "queens" => 12, "mandelbrot" => 2800, "permute" => 11, _ => 0 };
        if ((variant != "upstream" && variant != "matched") || size < 1 || size > limit || warmupCap < 1 || samples < 1 ||
            (variant == "upstream" && ((name == "queens" && size != 8) || (name == "permute" && size != 6))))
            throw new ArgumentException("invalid workload, size, oracle, or iteration count");

        var sieve = new Sieve(); var queens = new Queens(); var mandelbrot = new Mandelbrot(); var permute = new Permute();
        (int value, int checksum) Kernel()
        {
            switch (name)
            {
                case "sieve":
                    bool[] flags = new bool[size]; Array.Fill(flags, true);
                    int primes = sieve.RunSieve(flags, size);
                    return (primes, primes);
                case "mandelbrot":
                    int sum = mandelbrot.CalculateMandelbrot(size);
                    return (sum, sum);
                case "permute":
                    permute._count = 0; permute._v = new int[size];
                    if (variant == "matched") for (int i = 0; i < size; i++) permute._v[i] = i;
                    permute.CalculatePermutations(size);
                    for (int i = 0; i < size; i++)
                        if (permute._v[i] != (variant == "matched" ? i : 0)) throw new InvalidOperationException("permutation array not restored");
                    return (permute._count, permute._count);
                default:
                    if (variant == "matched") return new MatchedQueens(size).Run();
                    int checksum = 0;
                    for (int i = 0; i < 10; i++)
                    {
                        if (!queens.GenerateQueens()) return (0, checksum);
                        checksum += BoardChecksum(queens._queenRows, size);
                    }
                    return (1, checksum);
            }
        }

        uint sink = 2166136261;
        int Check((int value, int checksum) result)
        {
            if (result.value != expected) throw new InvalidOperationException($"oracle mismatch: expected {expected}, got {result.value}");
            sink = unchecked(((sink ^ (uint)result.checksum) * 16777619) ^ (uint)size);
            return result.value;
        }
        long Timed()
        {
            long start = Stopwatch.GetTimestamp();
            var result = Kernel();
            long ticks = Stopwatch.GetTimestamp() - start;
            Check(result);
            return Math.Max(1, (long)(ticks * (1_000_000_000.0 / Stopwatch.Frequency)));
        }
        if (args.Length == 7)
        {
            int value = Check(Kernel());
            Console.WriteLine($"{{\"result\":{value},\"sink\":{sink}}}"); Console.Out.Flush();
            return;
        }
        Console.WriteLine("{\"started\":true}"); Console.Out.Flush();
        long first = Timed();
        Console.WriteLine($"{{\"result\":{expected},\"first_ns\":{first}}}"); Console.Out.Flush();
        var warmup = new List<long> { first };
        bool stable = false;
        while (warmup.Count < warmupCap && !stable) { warmup.Add(Timed()); stable = Stable(warmup); }
        Check(Kernel());
        var steady = new List<long>();
        for (int i = 0; i < samples; i++) steady.Add(Timed());
        int final = Check(Kernel());
        string mode = RuntimeFeature.IsDynamicCodeSupported ? "CoreCLR" : "NativeAOT";
        Console.WriteLine($"{{\"result_final\":{final},\"warmup_ns\":[{string.Join(',', warmup)}],\"warmup_stable\":{stable.ToString().ToLowerInvariant()},\"steady_ns\":[{string.Join(',', steady)}],\"sink\":{sink},\"runtime\":{{\"engine\":\"dotnet\",\"mode\":\"{mode}\",\"version\":\"{Environment.Version}\",\"jit_enabled\":{RuntimeFeature.IsDynamicCodeSupported.ToString().ToLowerInvariant()}}}}}");
        Console.Out.Flush();
    }
}
