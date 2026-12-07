#include "utf8.h"
#include <algorithm>
#include <cstring>
#include <fstream>
#include <iostream>
#include <iterator>
#include <stdexcept>
#include <string>
#include <string_view>
#include <unordered_map>
#include <vector>

int main(int argc, char **argv) {
    try {
        if (argc != 2) throw std::runtime_error("expected input path");
        std::ifstream file(argv[1], std::ios::binary);
        if (!file) throw std::runtime_error("open failed");
        std::string data((std::istreambuf_iterator<char>(file)), {});
        if (file.bad()) throw std::runtime_error("read failed");
        std::unordered_map<std::string_view, uint64_t> counts;
        size_t start = 0, pos = 0;
        while (pos < data.size()) {
            uint32_t c;
            size_t width = decode(reinterpret_cast<const unsigned char *>(data.data() + pos), data.size() - pos, &c);
            if (!width) throw std::runtime_error("invalid UTF-8");
            if (whitespace(c)) {
                if (pos > start) ++counts[std::string_view(data.data() + start, pos - start)];
                start = pos + width;
            }
            pos += width;
        }
        if (pos > start) ++counts[std::string_view(data.data() + start, pos - start)];
        std::vector<std::string_view> keys;
        for (auto &entry : counts) keys.push_back(entry.first);
        std::sort(keys.begin(), keys.end(), [](auto a, auto b) {
            int order = std::memcmp(a.data(), b.data(), std::min(a.size(), b.size()));
            return order ? order < 0 : a.size() < b.size();
        });
        for (auto key : keys) std::cout.write(key.data(), static_cast<std::streamsize>(key.size())) << '\t' << counts.at(key) << '\n';
        if (!std::cout) throw std::runtime_error("write failed");
    } catch (const std::exception &e) { std::cerr << e.what() << '\n'; return 1; }
}
