#include "native.h"
#include <stdbool.h>
#include <string.h>

static bool token(unsigned char c) {
    return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') ||
           (c >= '0' && c <= '9') || (c && strchr("!#$%&'*+-.^_`|~", c));
}

static bool name_is(const unsigned char *name, size_t width, const char *literal) {
    if (width != strlen(literal)) return false;
    for (size_t i = 0; i < width; ++i) {
        unsigned char c = name[i];
        if (c >= 'A' && c <= 'Z') c += 'a' - 'A';
        if (c != (unsigned char)literal[i]) return false;
    }
    return true;
}

static bool crlf(const unsigned char *data, size_t size, size_t *at) {
    if (size - *at < 2 || data[*at] != '\r' || data[*at + 1] != '\n') return false;
    *at += 2;
    return true;
}

static bool request(const unsigned char *data, size_t size, FILE *out) {
    size_t at = 0;
    while (at < size && token(data[at])) ++at;
    if (!at || at == size || data[at++] != ' ') return false;
    bool get = at == 4 && !memcmp(data, "GET", 3);
    size_t start = at;
    if (at == size || data[at] != '/') return false;
    while (at < size && data[at] >= 33 && data[at] <= 126) ++at;
    size_t end = at;
    if (size - at < 9 || memcmp(data + at, " HTTP/1.", 8)) return false;
    at += 8;
    unsigned char version = data[at++];
    if ((version != '0' && version != '1') || !crlf(data, size, &at)) return false;
    bool host = false;
    while (!crlf(data, size, &at)) {
        size_t name = at;
        while (at < size && token(data[at])) ++at;
        if (name == at || at == size || data[at] != ':') return false;
        size_t width = at++ - name;
        if (name_is(data + name, width, "content-length") ||
            name_is(data + name, width, "transfer-encoding")) return false;
        bool is_host = name_is(data + name, width, "host");
        bool nonempty = false;
        while (at < size && (data[at] == '\t' || (data[at] >= 32 && data[at] <= 126))) {
            if (data[at] > 32) nonempty = true;
            ++at;
        }
        if (!crlf(data, size, &at)) return false;
        if (is_host) {
            if (host || !nonempty) return false;
            host = true;
        }
    }
    if (at != size || (version == '1' && !host)) return false;
    fputs(get ? "G\t" : "O\t", out);
    fwrite(data + start, 1, end - start, out);
    fputc('\n', out);
    return true;
}

int http(const unsigned char *data, size_t size, FILE *out) {
    while (size) {
        if (size < 2) return 3;
        size_t width = data[0] | (size_t)data[1] << 8;
        data += 2;
        size -= 2;
        if (width > size) return 3;
        if (width > 8192) fputs("L\n", out);
        else if (!request(data, width, out)) fputs("I\n", out);
        data += width;
        size -= width;
    }
    return 0;
}
