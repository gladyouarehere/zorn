// C++ std::regex control: PATTERN INPUT, prints LINES MATCHED LINESUM 0 NS.
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <fstream>
#include <iterator>
#include <regex>
#include <string>

static bool read_file(const char *path, std::string &out)
{
    std::ifstream f(path, std::ios::binary);
    if (!f) return false;
    out.assign(std::istreambuf_iterator<char>(f), std::istreambuf_iterator<char>());
    return !f.bad();
}

int main(int argc, char **argv)
{
    if (argc != 3) return 2;
    std::string pattern, in;
    if (!read_file(argv[1], pattern) || !read_file(argv[2], in)) return 2;
    std::uint64_t lines = 0, matched = 0, linesum = 0;
    auto start = std::chrono::steady_clock::now();
    std::regex re(pattern, std::regex::ECMAScript);
    const char *data = in.data();
    std::size_t n = in.size(), pos = 0;
    while (pos < n) {
        std::size_t end = in.find('\n', pos);
        if (end == std::string::npos) end = n;
        ++lines;
        if (std::regex_search(data + pos, data + end, re)) { ++matched; linesum += lines; }
        pos = end + 1;
    }
    auto elapsed = std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now() - start).count();
    int w = std::printf("%llu %llu %llu 0 %lld\n", static_cast<unsigned long long>(lines),
                        static_cast<unsigned long long>(matched), static_cast<unsigned long long>(linesum),
                        static_cast<long long>(elapsed));
    return w < 0 || std::fflush(stdout) ? 2 : 0;
}
