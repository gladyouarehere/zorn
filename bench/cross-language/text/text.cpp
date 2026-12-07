#include <atomic>
#include <chrono>
#include <cstdint>
#include <cstdlib>
#include <fstream>
#include <iostream>
#include <iterator>
#include <limits>
#include <new>
#include <string>
#include <string_view>
#include <vector>

static std::atomic<uint64_t> allocations{0};
void* operator new(std::size_t n) {
    allocations.fetch_add(1, std::memory_order_relaxed);
    if (void* p = std::malloc(n ? n : 1)) return p;
    throw std::bad_alloc();
}
void* operator new[](std::size_t n) { return ::operator new(n); }
void operator delete(void* p) noexcept { std::free(p); }
void operator delete[](void* p) noexcept { std::free(p); }
void operator delete(void* p, std::size_t) noexcept { std::free(p); }
void operator delete[](void* p, std::size_t) noexcept { std::free(p); }

using View = std::string_view;
using Result = std::pair<bool, uint64_t>;

static bool decode(View s, std::size_t& i, uint32_t& cp) {
    auto u = [&](std::size_t j) { return static_cast<unsigned char>(s[j]); };
    unsigned c = u(i++), n, min;
    if (c < 0x80) { cp = c; return true; }
    if (c >= 0xc2 && c <= 0xdf) { n = 1; cp = c & 31; min = 0x80; }
    else if (c >= 0xe0 && c <= 0xef) { n = 2; cp = c & 15; min = 0x800; }
    else if (c >= 0xf0 && c <= 0xf4) { n = 3; cp = c & 7; min = 0x10000; }
    else return false;
    if (n > s.size() - i) return false;
    while (n--) {
        c = u(i++);
        if ((c & 0xc0) != 0x80) return false;
        cp = (cp << 6) | (c & 63);
    }
    return cp >= min && cp <= 0x10ffff && !(cp >= 0xd800 && cp <= 0xdfff);
}

static Result csv(View s) {
    std::size_t i = 0;
    unsigned state = 0;
    uint64_t fields = 1, sum = 0;
    while (i < s.size()) {
        unsigned c = static_cast<unsigned char>(s[i]);
        if (state == 2) {
            if (c == '"') {
                if (i + 1 < s.size() && s[i + 1] == '"') { sum += 34; ++i; }
                else state = 3;
            } else {
                if ((c < 32 && c != '\r' && c != '\n') || c == 127) return {false, 0};
                sum += c;
            }
        } else if (c == ',') { ++fields; state = 0; }
        else if (c == '\r' && i + 1 < s.size() && s[i + 1] == '\n') {
            if (fields != 4) return {false, 0};
            sum += fields * 13 + 257; fields = 1; state = 0; ++i;
        } else if (c == '\r' || c == '\n' || state == 3) return {false, 0};
        else if (c == '"') { if (state != 0) return {false, 0}; state = 2; }
        else { if (c < 32 || c == 127) return {false, 0}; state = 1; sum += c; }
        ++i;
    }
    if (state == 2) return {false, 0};
    if (state != 0 || fields != 1) {
        if (fields != 4) return {false, 0};
        sum += fields * 13 + 257;
    }
    return {true, sum};
}
static bool take(View& s, View delim, View& part) {
    auto p = s.find(delim);
    if (p == View::npos) return false;
    part = s.substr(0, p); s.remove_prefix(p + delim.size()); return true;
}
static bool number(View s, uint64_t limit, uint64_t& value) {
    if (s.empty()) return false;
    value = 0;
    for (unsigned char c : s) {
        if (c < '0' || c > '9' || value > (limit - (c - '0')) / 10) return false;
        value = value * 10 + c - '0';
    }
    return true;
}
static Result log_parse(View s) {
    uint64_t sum = 0;
    while (!s.empty()) {
        View line, rest, ip, part, user, date, method, path, status_str;
        if (!take(s, "\n", line)) return {false, 0};
        for (unsigned char c : line) sum += c;
        sum += 10 + 257;
        rest = line;
        if (!take(rest, " - ", ip)) return {false, 0};
        for (int i = 0; i < 4; ++i) {
            if (i < 3) { if (!take(ip, ".", part)) return {false, 0}; }
            else { part = ip; }
            uint64_t val;
            if (part.size() > 3 || !number(part, 255, val)) return {false, 0};
        }
        if (!take(rest, " [", user) || user.empty() || user.find_first_of(" \r\n") != View::npos ||
            !take(rest, "] \"", date) || date.empty() || date.find_first_of("[]\r\n") != View::npos ||
            !take(rest, " ", method) || method.empty()) return {false, 0};
        for (unsigned char c : method) if (c < 'A' || c > 'Z') return {false, 0};
        if (!take(rest, " ", path) || path.empty() || path.find_first_of("\r\n") != View::npos ||
            rest.substr(0, 10) != "HTTP/1.1\" ") return {false, 0};
        rest.remove_prefix(10);
        if (!take(rest, " ", status_str) || status_str.size() != 3) return {false, 0};
        uint64_t status, bytes;
        if (!number(status_str, 599, status) || status < 100 || !number(rest, UINT32_MAX, bytes)) return {false, 0};
        sum += status * 13 + bytes;
    }
    return {true, sum};
}
static Result kernel(View input, int op) {
    std::size_t i = 0; uint32_t cp;
    while (i < input.size()) if (!decode(input, i, cp)) return {false, 0};
    std::string text(input);
    if (op == 0) return {true, text.size()};
    if (op == 1) {
        std::size_t pos = 0; uint64_t sum = 0;
        while ((pos = text.find("needle", pos)) != std::string::npos) { sum += pos + 257; pos += 6; }
        return {true, sum};
    }
    if (op == 2) {
        std::size_t pos = 0; uint64_t sum = 0;
        while (pos < text.size()) {
            auto end = std::min(pos + 4096, text.size());
            while (end < text.size() && (static_cast<unsigned char>(text[end]) & 0xc0) == 0x80) ++end;
            auto part = text.substr(pos, end - pos);
            sum += part.size() + static_cast<unsigned char>(part[0]); pos = end;
        }
        return {true, sum};
    }
    if (op == 3) {
        i = 0; uint64_t sum = 0;
        while (i < text.size()) { if (!decode(text, i, cp)) std::abort(); sum += cp; }
        return {true, sum};
    }
    return op == 4 ? csv(text) : log_parse(text);
}
int main(int argc, char** argv) {
    if (argc != 5) return 2;
    std::ifstream stream(argv[1], std::ios::binary);
    if (!stream) return 2;
    std::string input((std::istreambuf_iterator<char>(stream)), std::istreambuf_iterator<char>());
    int op = std::stoi(argv[2]), warmup = std::stoi(argv[3]), samples = std::stoi(argv[4]);
    if (op < 0 || op > 5 || warmup < 0 || samples < 1) return 2;
    std::vector<uint64_t> times, counts;
    times.reserve(samples); counts.reserve(samples);
    Result expected{false, 0};
    for (int i = 0; i < warmup + samples; ++i) {
        auto before = allocations.load(std::memory_order_relaxed);
        auto start = std::chrono::steady_clock::now();
        auto result = kernel(input, op);
        auto ns = std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now() - start).count();
        auto count = allocations.load(std::memory_order_relaxed) - before;
        if (i == 0) expected = result; else if (result != expected) return 2;
        if (i >= warmup) { times.push_back(ns); counts.push_back(count); }
    }
    std::cout << "{\"accepted\":" << (expected.first ? "true" : "false") << ",\"checksum\":" << expected.second << ",\"ns_per_step\":[";
    for (int i = 0; i < samples; ++i) std::cout << (i ? "," : "") << times[i];
    std::cout << "],\"allocation_calls\":[";
    for (int i = 0; i < samples; ++i) std::cout << (i ? "," : "") << counts[i];
    std::cout << "]}\n";
}
