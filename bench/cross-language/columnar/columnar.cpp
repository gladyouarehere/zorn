// Columnar query benchmark: C++ port. See README.md for the contract.
// usage: columnar ROWS MODE WARMUP ITERATIONS   (MODE 0 filter, 1 aggregate, 2 join)
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <vector>

namespace {

using U = uint32_t;
constexpr U GROUPS = 65536;
constexpr U KEY_MULTIPLIER = 0x2545F491u;
constexpr U HASH_MULTIPLIER = 0x9E3779B1u;
constexpr U FNV_BASIS = 2166136261u;
constexpr U FNV_PRIME = 16777619u;
const char *const USAGE = "usage: columnar ROWS MODE WARMUP ITERATIONS";

struct Table {
    U n = 0, m = 0;
    std::vector<U> cust, grp, quantity, price, discount, date, dkey, region;
    U revenue(U i) const { return price[i] * (100 - discount[i]); }
};

struct Result {
    uint64_t count = 0, total = 0;
    U digest = 0;
};

[[noreturn]] void fail(const char *what) {
    std::fprintf(stderr, "columnar: %s\n", what);
    std::exit(2);
}

uint64_t now_ns() {
    return static_cast<uint64_t>(std::chrono::duration_cast<std::chrono::nanoseconds>(
                                     std::chrono::steady_clock::now().time_since_epoch())
                                     .count());
}

U next(U &x) {
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    return x;
}

U fold(U h, U v) { return (h ^ v) * FNV_PRIME; }

U capacity(U entries) {
    U cap = 1;
    while (cap < 2 * entries)
        cap *= 2;
    return cap;
}

U bits_for(U cap) {
    U bits = 0;
    while ((U{1} << bits) < cap)
        bits++;
    return bits;
}

U slot_of(U key, U bits) { return bits ? (key * HASH_MULTIPLIER) >> (32 - bits) : 0; }

Table generate(U n) {
    Table t;
    t.n = n;
    t.m = n / 8 ? n / 8 : 1;
    for (auto *col : {&t.cust, &t.grp, &t.quantity, &t.price, &t.discount, &t.date})
        col->resize(n);
    t.dkey.resize(t.m);
    t.region.resize(t.m);
    U x = 2463534242u, domain = t.m + t.m / 4;
    for (U j = 0; j < t.m; j++) {
        t.dkey[j] = (j * KEY_MULTIPLIER) & 0x7FFFFFFFu;
        t.region[j] = next(x) % 25;
    }
    for (U i = 0; i < n; i++) {
        t.cust[i] = ((next(x) % domain) * KEY_MULTIPLIER) & 0x7FFFFFFFu;
        t.grp[i] = (next(x) % GROUPS) * 7919 + 1;
        t.quantity[i] = next(x) % 50 + 1;
        t.price[i] = next(x) % 100000 + 100;
        t.discount[i] = next(x) % 11;
        t.date[i] = next(x) % 2557;
    }
    return t;
}

Result filter(const Table &t) {
    std::vector<U> sel;
    for (U i = 0; i < t.n; i++)
        if (t.date[i] >= 365 && t.date[i] < 1460 && t.discount[i] >= 2 && t.discount[i] <= 8 && t.quantity[i] < 30)
            sel.push_back(i);
    Result r;
    r.count = sel.size();
    for (U i : sel) {
        U rev = t.revenue(i);
        r.total += rev;
        r.digest += fold(fold(FNV_BASIS, i), rev);
    }
    return r;
}

Result aggregate(const Table &t) {
    U cap = capacity(t.n < GROUPS ? t.n : GROUPS), bits = bits_for(cap), mask = cap - 1;
    std::vector<U> slots(cap), key, count, qty, low, high;
    std::vector<uint64_t> sum;
    for (U i = 0; i < t.n; i++) {
        U k = t.grp[i], s = slot_of(k, bits), g;
        while ((g = slots[s]) && key[g - 1] != k)
            s = (s + 1) & mask;
        U rev = t.revenue(i), p = t.price[i];
        if (!g) {
            slots[s] = static_cast<U>(key.size()) + 1;
            key.push_back(k);
            count.push_back(1);
            qty.push_back(t.quantity[i]);
            sum.push_back(rev);
            low.push_back(p);
            high.push_back(p);
        } else {
            g--;
            count[g]++;
            qty[g] += t.quantity[i];
            sum[g] += rev;
            if (p < low[g])
                low[g] = p;
            if (p > high[g])
                high[g] = p;
        }
    }
    Result r;
    r.count = key.size();
    for (size_t g = 0; g < key.size(); g++) {
        U h = fold(fold(fold(FNV_BASIS, key[g]), count[g]), qty[g]);
        h = fold(fold(h, static_cast<U>(sum[g])), static_cast<U>(sum[g] >> 32));
        r.digest += fold(fold(h, low[g]), high[g]);
        r.total += sum[g];
    }
    return r;
}

Result join(const Table &t) {
    U cap = capacity(t.m), bits = bits_for(cap), mask = cap - 1;
    std::vector<U> slots(cap);
    for (U j = 0; j < t.m; j++) {
        U s = slot_of(t.dkey[j], bits);
        while (slots[s])
            s = (s + 1) & mask;
        slots[s] = j + 1;
    }
    std::vector<U> left, right;
    for (U i = 0; i < t.n; i++) {
        U k = t.cust[i], s = slot_of(k, bits), e;
        while ((e = slots[s])) {
            if (t.dkey[e - 1] == k) {
                left.push_back(i);
                right.push_back(e - 1);
                break;
            }
            s = (s + 1) & mask;
        }
    }
    Result r;
    r.count = left.size();
    for (size_t k = 0; k < left.size(); k++) {
        U i = left[k], j = right[k], region = t.region[j];
        r.total += static_cast<uint64_t>(t.revenue(i)) * (region + 1);
        r.digest += fold(fold(fold(FNV_BASIS, i), j), region);
    }
    return r;
}

U arg(const char *s, U max) {
    char *end;
    unsigned long v = std::strtoul(s, &end, 10);
    if (*s < '0' || *s > '9' || *end || v > max)
        fail(USAGE);
    return static_cast<U>(v);
}

} // namespace

int main(int argc, char **argv) {
    if (argc != 5)
        fail(USAGE);
    U n = arg(argv[1], U{1} << 24), mode = arg(argv[2], 2), warmup = arg(argv[3], 1000),
      iterations = arg(argv[4], 1000);
    if (!n)
        fail("ROWS must be positive");
    static const char *const names[] = {"filter", "aggregate", "join"};
    Result (*const run[])(const Table &) = {filter, aggregate, join};
    uint64_t start = now_ns();
    const Table t = generate(n);
    uint64_t generate_ns = now_ns() - start;
    std::vector<Result> results(iterations);
    std::vector<uint64_t> elapsed(iterations);
    for (U k = 0; k < warmup; k++)
        (void)run[mode](t);
    for (U k = 0; k < iterations; k++) {
        start = now_ns();
        results[k] = run[mode](t);
        elapsed[k] = now_ns() - start;
    }
    std::printf("{\"rows\":%u,\"mode\":\"%s\",\"generate_ns\":%llu", n, names[mode],
                static_cast<unsigned long long>(generate_ns));
    const char *const fields[] = {"elapsed_ns", "counts", "totals", "digests"};
    for (int f = 0; f < 4; f++) {
        std::printf(",\"%s\":[", fields[f]);
        for (U k = 0; k < iterations; k++) {
            uint64_t v = f == 0 ? elapsed[k] : f == 1 ? results[k].count : f == 2 ? results[k].total : results[k].digest;
            std::printf("%s%llu", k ? "," : "", static_cast<unsigned long long>(v));
        }
        std::putchar(']');
    }
    std::puts("}");
    return 0;
}
