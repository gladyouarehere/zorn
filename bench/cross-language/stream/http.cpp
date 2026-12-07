#include <cstdio>
#include <string_view>

namespace {
bool token(char c) {
    constexpr std::string_view punctuation = "!#$%&'*+-.^_`|~";
    return (c >= '0' && c <= '9') || (c >= 'a' && c <= 'z') ||
           (c >= 'A' && c <= 'Z') || punctuation.find(c) != std::string_view::npos;
}

bool tokens(std::string_view text) {
    if (text.empty()) return false;
    for (char c : text) if (!token(c)) return false;
    return true;
}

bool name_is(std::string_view name, std::string_view lower) {
    if (name.size() != lower.size()) return false;
    for (size_t i = 0; i < name.size(); ++i) {
        char c = name[i];
        if (c >= 'A' && c <= 'Z') c += 'a' - 'A';
        if (c != lower[i]) return false;
    }
    return true;
}

bool take(std::string_view &data, std::string_view separator, std::string_view &part) {
    const auto at = data.find(separator);
    if (at == std::string_view::npos) return false;
    part = data.substr(0, at);
    data.remove_prefix(at + separator.size());
    return true;
}

bool request(std::string_view data, FILE *out) {
    std::string_view line, method, target;
    if (!take(data, "\r\n", line) || !take(line, " ", method) || !take(line, " ", target) ||
        !tokens(method) || target.empty() || target[0] != '/') return false;
    const bool http11 = line == "HTTP/1.1";
    if (!http11 && line != "HTTP/1.0") return false;
    for (char c : target) if (c < 33 || c > 126) return false;

    bool host = false;
    while (take(data, "\r\n", line)) {
        if (line.empty()) {
            if (!data.empty() || (http11 && !host)) return false;
            std::fputs(method == "GET" ? "G\t" : "O\t", out);
            std::fwrite(target.data(), 1, target.size(), out);
            std::fputc('\n', out);
            return true;
        }
        std::string_view name;
        if (!take(line, ":", name) || !tokens(name) || name_is(name, "content-length") ||
            name_is(name, "transfer-encoding")) return false;
        bool nonempty = false;
        for (char c : line) {
            if (c != '\t' && (c < 32 || c > 126)) return false;
            if (c > 32) nonempty = true;
        }
        if (name_is(name, "host")) {
            if (host || !nonempty) return false;
            host = true;
        }
    }
    return false;
}
}

extern "C" int http(const unsigned char *data, size_t size, FILE *out) {
    while (size) {
        if (size < 2) return 3;
        const size_t width = data[0] | static_cast<size_t>(data[1]) << 8;
        data += 2;
        size -= 2;
        if (width > size) return 3;
        if (width > 8192) std::fputs("L\n", out);
        else if (!request({reinterpret_cast<const char *>(data), width}, out)) std::fputs("I\n", out);
        data += width;
        size -= width;
    }
    return 0;
}
