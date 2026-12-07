#include <algorithm>
#include <chrono>
#include <cstdint>
#include <fstream>
#include <iostream>
#include <stdexcept>
#include <string>
#include <type_traits>
#include <vector>

using std::size_t;

template <class T> void quick(std::vector<T>& a, size_t lo, size_t hi) {
    if (hi - lo < 2) return;
    T pivot = a[lo + (hi - lo) / 2];
    size_t lt = lo, i = lo, gt = hi;
    while (i < gt) {
        if (a[i] < pivot) { std::swap(a[lt++], a[i++]); }
        else if (a[i] > pivot) { --gt; std::swap(a[i], a[gt]); }
        else ++i;
    }
    quick(a, lo, lt); quick(a, gt, hi);
}
template <class T> void to_buffer(std::vector<T>& a, std::vector<T>& b, size_t src, size_t dst) {
    if constexpr (std::is_same_v<T, std::string>) std::swap(a[src], b[dst]);
    else b[dst] = a[src];
}
template <class T> void merge_sort(std::vector<T>& a, std::vector<T>& b) {
    const size_t n = a.size();
    for (size_t width = 1; width < n; width *= 2) {
        for (size_t start = 0; start < n;) {
            size_t mid = std::min(start + width, n), end = std::min(mid + width, n);
            size_t left = start, right = mid, out = start;
            while (left < mid && right < end) {
                if (a[left] <= a[right]) to_buffer(a, b, left++, out++);
                else to_buffer(a, b, right++, out++);
            }
            while (left < mid) to_buffer(a, b, left++, out++);
            while (right < end) to_buffer(a, b, right++, out++);
            start = end;
        }
        a.swap(b);
    }
}
template <class T> void sift(std::vector<T>& a, size_t root, size_t end) {
    while (root * 2 + 1 < end) {
        size_t child = root * 2 + 1;
        if (child + 1 < end && a[child] < a[child + 1]) ++child;
        if (a[root] >= a[child]) return;
        std::swap(a[root], a[child]); root = child;
    }
}
template <class T> void heap_sort(std::vector<T>& a) {
    for (size_t start = a.size() / 2; start > 0;) sift(a, --start, a.size());
    for (size_t end = a.size(); end > 1;) { --end; std::swap(a[0], a[end]); sift(a, 0, end); }
}
unsigned digit(int64_t value, size_t pass) {
    return static_cast<unsigned>((static_cast<uint32_t>(value + INT64_C(2147483648)) >> (pass * 8)) & 255U);
}
unsigned digit(const std::string& value, size_t pass) { return static_cast<unsigned char>(value[9 - pass]); }
template <class T> void radix_sort(std::vector<T>& a, std::vector<T>& b) {
    constexpr size_t passes = std::is_same_v<T, std::string> ? 10 : 4;
    for (size_t pass = 0; pass < passes; ++pass) {
        size_t count[256] = {};
        for (const T& v : a) ++count[digit(v, pass)];
        size_t pos = 0;
        for (size_t& c : count) { size_t length = c; c = pos; pos += length; }
        for (size_t i = 0; i < a.size(); ++i) {
            unsigned d = digit(a[i], pass); to_buffer(a, b, i, count[d]++);
        }
        a.swap(b);
    }
}
template <class T> T sentinel();
template <> int64_t sentinel<int64_t>() { return INT64_C(2147483648); }
template <> std::string sentinel<std::string>() { return "~~~~~~~~~~"; }
template <class T> void searches(const std::vector<T>& a, std::vector<size_t>& answers) {
    const T missing = sentinel<T>();
    for (size_t q = 0; q < a.size(); ++q) {
        const T& key = q % 2 == 0 ? a[(q * 7919) % a.size()] : missing;
        size_t lo = 0, hi = a.size();
        while (lo < hi) { size_t mid = lo + (hi - lo) / 2; if (a[mid] < key) lo = mid + 1; else hi = mid; }
        answers[q] = lo;
    }
}
uint32_t hash(int64_t value) {
    if (value < -INT64_C(2147483648) || value > INT64_C(2147483647))
        throw std::runtime_error("integer outside input range");
    uint32_t key = static_cast<uint32_t>(value + INT64_C(2147483648)), h = 2166136261U;
    for (unsigned j = 0; j < 4; ++j) h = (h ^ ((key >> (j * 8)) & 255U)) * 16777619U;
    return h;
}
uint32_t hash(const std::string& value) {
    uint32_t h = 2166136261U;
    for (unsigned char c : value) h = (h ^ c) * 16777619U;
    return h;
}
template <class T> void verify(const std::vector<T>& a, const std::vector<size_t>& answers, uint64_t expected) {
    uint32_t x = 0, sum = 0;
    for (size_t i = 0; i < a.size(); ++i) {
        if (i && a[i - 1] > a[i]) throw std::runtime_error("not sorted");
        uint32_t h = hash(a[i]); x ^= h; sum += h;
        if (!answers.empty()) {
            size_t answer = answers[i];
            if (i % 2) { if (answer != a.size()) throw std::runtime_error("missing key found"); }
            else {
                const T& key = a[(i * 7919) % a.size()];
                if (answer >= a.size() || a[answer] != key || (answer && a[answer - 1] >= key))
                    throw std::runtime_error("invalid lower bound");
            }
        }
    }
    if (((uint64_t{x} << 32) | sum) != expected) throw std::runtime_error("permutation mismatch");
}
template <class T> int run(const std::string& algorithm, const char* path, int warmup, int samples, uint64_t expected) {
    std::ifstream input(path);
    std::vector<T> source;
    T value;
    while (input >> value) source.push_back(value);
    if (!input.eof() || source.empty()) throw std::runtime_error("invalid input");
    std::vector<uint64_t> times;
    for (int iteration = 0; iteration < warmup + samples; ++iteration) {
        std::vector<T> a = source, b(a.size());
        std::vector<size_t> answers(algorithm == "binary_search" ? a.size() : 0);
        auto start = std::chrono::steady_clock::now();
        if (algorithm == "quicksort") quick(a, 0, a.size());
        else if (algorithm == "mergesort") merge_sort(a, b);
        else if (algorithm == "heapsort") heap_sort(a);
        else if (algorithm == "radix") radix_sort(a, b);
        else if (algorithm == "binary_search") searches(a, answers);
        else throw std::runtime_error("unknown algorithm");
        auto elapsed = std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now() - start).count();
        verify(a, answers, expected);
        if (iteration >= warmup) times.push_back(static_cast<uint64_t>(elapsed));
    }
    std::cout << "{\"checksum\":\"" << expected << "\",\"ns_per_step\":[";
    for (size_t i = 0; i < times.size(); ++i) std::cout << (i ? "," : "") << times[i];
    std::cout << "]}\n";
    return 0;
}
int main(int argc, char **argv) {
    try {
        if (argc != 7) throw std::runtime_error("kind algorithm input warmup samples checksum required");
        std::string kind = argv[1];
        int warmup = std::stoi(argv[4]), samples = std::stoi(argv[5]);
        uint64_t expected = std::stoull(argv[6]);
        if (warmup < 0 || samples < 1) throw std::runtime_error("invalid sample count");
        if (kind == "i64") return run<int64_t>(argv[2], argv[3], warmup, samples, expected);
        if (kind == "string") return run<std::string>(argv[2], argv[3], warmup, samples, expected);
        throw std::runtime_error("invalid kind");
    } catch (const std::exception& e) { std::cerr << e.what() << '\n'; return 1; }
}
