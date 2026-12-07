#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <iostream>
#include <string>
#include <unordered_map>
#include <vector>

using Map = std::unordered_map<std::string, uint64_t>;

static uint32_t fingerprint(const Map &map) {
    uint32_t sum = 0;
    for (const auto &entry : map) {
        uint32_t hash = 2166136261u;
        for (unsigned char c : entry.first) hash = (hash ^ c) * 16777619u;
        sum += hash ^ static_cast<uint32_t>(entry.second);
    }
    return sum;
}

int main(int argc, char **argv) {
    if (argc != 3) return 2;
    size_t n = std::stoul(argv[1]);
    unsigned op = std::stoul(argv[2]);
    if (!n || n >= 1000000 || op > 8) return 2;
    std::vector<std::string> keys;
    keys.reserve(2 * n);
    for (size_t i = 0; i < 2 * n; ++i) {
        char buffer[9];
        std::snprintf(buffer, sizeof buffer, "%08x", static_cast<unsigned>(i));
        keys.emplace_back(buffer);
    }
    unsigned bands = 0;
    for (size_t bound = 1; bound <= n; bound *= 2) ++bands;
    std::vector<size_t> ranks;
    uint32_t random = 1;
    for (size_t i = 0; i < (n + 1) / 2; ++i) {
        random = random * 1664525u + 1013904223u;
        unsigned band = (random >> 8) % bands;
        random = random * 1664525u + 1013904223u;
        size_t width = size_t{1} << band;
        ranks.push_back((width - 1 + (random >> 8) % width) % n);
    }
    Map map;
    if (op != 0 && op != 8)
        for (size_t i = 0; i < n; ++i) map.emplace(keys[i], i + 1);
    uint32_t result = 0;
    auto start = std::chrono::steady_clock::now();
    if (op == 0 || op == 8) {
        if (op == 8) map.reserve(n);
        for (size_t i = 0; i < n; ++i) { map.emplace(keys[i], i + 1); ++result; }
    } else if (op == 1) {
        for (size_t i = 0; i < n; ++i) result += static_cast<uint32_t>(map.at(keys[i]));
    } else if (op == 2) {
        for (size_t i = 0; i < n; ++i) result += map.find(keys[n + i]) == map.end();
    } else if (op == 3) {
        for (size_t i = 0; i < n; ++i) {
            size_t rank = ranks[i / 2];
            if (i % 2 == 0) result += static_cast<uint32_t>(map.at(keys[rank]));
            else result += map.find(keys[n + rank]) == map.end();
        }
    } else if (op == 4) {
        for (size_t i = 0; i < n; ++i) result += static_cast<uint32_t>(++map.at(keys[i]));
    } else if (op == 5) {
        for (size_t i = 0; i < n; ++i) {
            if (map.erase(keys[i]) != 1 || !map.emplace(keys[i], i + 2).second) return 3;
            ++result;
        }
    } else if (op == 6) {
        for (size_t i = 0; i < n; ++i) result += static_cast<uint32_t>(map.erase(keys[i]));
    } else {
        result = fingerprint(map);
    }
    auto elapsed = std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now() - start).count();
    if (map.size() != (op == 6 ? 0 : n)) return 3;
    std::cout << "{\"result\":" << result << ",\"fingerprint\":" << fingerprint(map)
              << ",\"ns\":" << elapsed << "}\n";
}
