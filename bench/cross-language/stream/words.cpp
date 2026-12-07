#include "../word_count/utf8.h"
#include <algorithm>
#include <cinttypes>
#include <cstdio>
#include <cstring>
#include <string_view>
#include <unordered_map>
#include <vector>

extern "C" int words(const unsigned char *data, size_t size, FILE *out) {
    std::unordered_map<std::string_view, uint64_t> counts;
    auto word = [&](size_t start, size_t end) {
        if (end > start) ++counts[{reinterpret_cast<const char *>(data + start), end - start}];
    };
    size_t start = 0;
    for (size_t pos = 0; pos < size;) {
        uint32_t scalar;
        size_t width = decode(data + pos, size - pos, &scalar);
        if (!width) return 3;
        if (whitespace(scalar)) {
            word(start, pos);
            start = pos + width;
        }
        pos += width;
    }
    word(start, size);
    std::vector<std::string_view> keys;
    for (const auto &entry : counts) keys.push_back(entry.first);
    std::sort(keys.begin(), keys.end());
    for (auto key : keys) {
        fwrite(key.data(), 1, key.size(), out);
        fprintf(out, "\t%" PRIu64 "\n", counts.at(key));
    }
    return 0;
}
