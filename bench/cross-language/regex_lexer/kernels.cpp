// Thompson NFA simulation, lazily built DFA, and source lexer in C++17 (README.md).
#include "native.h"
#include <algorithm>
#include <array>
#include <cstring>
#include <vector>

namespace {

enum Op : uint8_t { OP_MATCH, OP_RANGE, OP_SPLIT, OP_JMP };
constexpr uint32_t DFA_LIMIT = 10000;
constexpr uint32_t TABLE_SIZE = 2 * DFA_LIMIT;

struct Nfa {
    uint32_t n = 0, start = 0;
    std::vector<uint8_t> op, lo, hi;
    std::vector<uint32_t> x, y;
    std::vector<uint32_t> mark;  // visited marks of the current closure
    uint32_t gen = 0;
    std::vector<uint32_t> stack;

    bool load(const unsigned char *p, size_t len)
    {
        if (len < 8 || std::memcmp(p, "ZRX1", 4) != 0) return false;
        n = uint32_t(p[4]) | uint32_t(p[5]) << 8;
        start = uint32_t(p[6]) | uint32_t(p[7]) << 8;
        if (n == 0 || start >= n || len != 8 + size_t(n) * 8) return false;
        op.resize(n); lo.resize(n); hi.resize(n);
        x.resize(n); y.resize(n); mark.assign(n, 0); stack.resize(n);
        for (uint32_t i = 0; i < n; ++i) {
            const unsigned char *q = p + 8 + size_t(i) * 8;
            op[i] = q[0];
            lo[i] = q[1];
            hi[i] = q[2];
            x[i] = uint32_t(q[4]) | uint32_t(q[5]) << 8;
            y[i] = uint32_t(q[6]) | uint32_t(q[7]) << 8;
            if (op[i] > OP_JMP || x[i] >= n || y[i] >= n) return false;
        }
        return true;
    }

    void next_gen()
    {
        if (++gen == 0) {
            std::fill(mark.begin(), mark.end(), 0);
            gen = 1;
        }
    }

    // Add the closure of s to list (RANGE and MATCH states only); returns the new length.
    uint32_t add(uint32_t s, uint32_t *list, uint32_t len)
    {
        // Marking on push keeps every state on the stack at most once.
        uint32_t top = 0;
        if (mark[s] == gen) return len;
        mark[s] = gen;
        stack[top++] = s;
        while (top) {
            s = stack[--top];
            uint32_t succ[2], count = 0;
            switch (op[s]) {
            case OP_SPLIT: succ[count++] = x[s]; succ[count++] = y[s]; break;
            case OP_JMP: succ[count++] = x[s]; break;
            default: list[len++] = s; break;
            }
            for (uint32_t i = 0; i < count; ++i)
                if (mark[succ[i]] != gen) { mark[succ[i]] = gen; stack[top++] = succ[i]; }
        }
        return len;
    }
};

// Advances pos past the next '\n' or to the end of input.
size_t skip_line(const unsigned char *in, size_t pos, size_t n)
{
    if (pos >= n) return n;
    const void *nl = std::memchr(in + pos, '\n', n - pos);
    return nl ? size_t(static_cast<const unsigned char *>(nl) - in) + 1 : n;
}

struct Dfa {
    std::vector<int32_t> trans;       // states * 256, -1 = not built yet
    std::vector<uint32_t> offset{0};  // states + 1 offsets into members
    std::vector<uint32_t> members;
    std::vector<uint8_t> accept;
    std::vector<int32_t> table = std::vector<int32_t>(TABLE_SIZE, -1);  // open addressing

    uint32_t count() const { return uint32_t(accept.size()); }

    // Intern the sorted set; returns its state id or -1 at the limit.
    int32_t intern(const Nfa &m, uint32_t *set, uint32_t len)
    {
        std::sort(set, set + len);
        uint32_t h = 2166136261u;
        for (uint32_t i = 0; i < len; ++i) h = (h ^ set[i]) * 16777619u;
        for (uint32_t slot = h % TABLE_SIZE;; slot = (slot + 1) % TABLE_SIZE) {
            int32_t id = table[slot];
            if (id < 0) {
                if (count() == DFA_LIMIT) return -1;
                id = int32_t(count());
                table[slot] = id;
                members.insert(members.end(), set, set + len);
                offset.push_back(uint32_t(members.size()));
                uint8_t acc = 0;
                for (uint32_t i = 0; i < len; ++i) acc |= m.op[set[i]] == OP_MATCH;
                accept.push_back(acc);
                trans.resize(trans.size() + 256, -1);
                return id;
            }
            uint32_t a = offset[id], b = offset[id + 1];
            if (b - a == len && std::equal(set, set + len, members.begin() + a)) return id;
        }
    }
};

}  // namespace

extern "C" int rx_nfa(const unsigned char *prog, size_t prog_len, const unsigned char *in, size_t n, uint64_t *out)
{
    Nfa m;
    if (!m.load(prog, prog_len)) return -1;
    std::vector<uint32_t> cur(m.n), nxt(m.n);
    uint64_t lines = 0, matched = 0, linesum = 0, steps = 0;
    size_t pos = 0;
    while (pos < n) {
        ++lines;
        m.next_gen();
        uint32_t len = m.add(m.start, cur.data(), 0);
        bool accept = false;
        for (uint32_t i = 0; i < len; ++i) accept |= m.op[cur[i]] == OP_MATCH;
        while (pos < n && in[pos] != '\n' && !accept) {
            unsigned c = in[pos++];
            m.next_gen();
            uint32_t next_len = 0;
            for (uint32_t i = 0; i < len; ++i) {
                uint32_t s = cur[i];
                if (m.op[s] != OP_RANGE) continue;
                ++steps;
                if (m.lo[s] <= c && c <= m.hi[s]) next_len = m.add(m.x[s], nxt.data(), next_len);
            }
            next_len = m.add(m.start, nxt.data(), next_len);
            for (uint32_t i = 0; i < next_len; ++i) accept |= m.op[nxt[i]] == OP_MATCH;
            cur.swap(nxt);
            len = next_len;
        }
        if (accept) { ++matched; linesum += lines; }
        pos = skip_line(in, pos, n);
    }
    out[0] = lines; out[1] = matched; out[2] = linesum; out[3] = steps;
    return 0;
}

extern "C" int rx_dfa(const unsigned char *prog, size_t prog_len, const unsigned char *in, size_t n, uint64_t *out)
{
    Nfa m;
    if (!m.load(prog, prog_len)) return -1;
    std::vector<uint32_t> set(m.n);
    Dfa d;
    m.next_gen();
    int32_t initial = d.intern(m, set.data(), m.add(m.start, set.data(), 0));
    uint64_t lines = 0, matched = 0, linesum = 0;
    size_t pos = 0;
    while (pos < n) {
        ++lines;
        int32_t s = initial;
        while (pos < n && in[pos] != '\n' && !d.accept[s]) {
            unsigned c = in[pos++];
            int32_t t = d.trans[size_t(s) * 256 + c];
            if (t < 0) {
                m.next_gen();
                uint32_t len = 0;
                for (uint32_t i = d.offset[s]; i < d.offset[s + 1]; ++i) {
                    uint32_t q = d.members[i];
                    if (m.op[q] == OP_RANGE && m.lo[q] <= c && c <= m.hi[q]) len = m.add(m.x[q], set.data(), len);
                }
                len = m.add(m.start, set.data(), len);
                t = d.intern(m, set.data(), len);
                if (t < 0) return -1;
                d.trans[size_t(s) * 256 + c] = t;
            }
            s = t;
        }
        if (d.accept[s]) { ++matched; linesum += lines; }
        pos = skip_line(in, pos, n);
    }
    out[0] = lines; out[1] = matched; out[2] = linesum; out[3] = d.count();
    return 0;
}

// --- Lexer -------------------------------------------------------------------

namespace {

enum Kind { K_IDENT = 1, K_KEYWORD, K_INT, K_FLOAT, K_STRING, K_PUNCT, K_COMMENT };
// Byte classes: 1 identifier start, 2 digit, 4 whitespace, 8 single-byte punctuation.
enum Class : uint8_t { C_ALPHA = 1, C_DIGIT = 2, C_SPACE = 4, C_PUNCT = 8 };

std::array<uint8_t, 256> classes()
{
    std::array<uint8_t, 256> t{};
    for (int c = 'A'; c <= 'Z'; ++c) t[c] = t[c + 32] = C_ALPHA;
    t['_'] = C_ALPHA;
    for (int c = '0'; c <= '9'; ++c) t[c] = C_DIGIT;
    t[' '] = t['\t'] = t['\r'] = t['\n'] = C_SPACE;
    for (const char *p = "{}()[],;:.+-*/%<>=!&|^~?@#"; *p; ++p) t[static_cast<unsigned char>(*p)] = C_PUNCT;
    return t;
}

// Keywords packed little-endian into an integer (all are at most 6 bytes).
bool keyword(const unsigned char *s, size_t len)
{
    if (len > 6) return false;
    uint64_t w = 0;
    for (size_t i = len; i-- > 0;) w = w * 256 + s[i];
    return w == 28262 || w == 7628140 || w == 7632237 || w == 26217 || w == 1702063205 || w == 435610544247
        || w == 7499622 || w == 28265 || w == 121437875889522 || w == 127970521019507 || w == 1819043171
        || w == 1702195828 || w == 435728179558 || w == 1819047278 || w == 448345170285 || w == 500186443369;
}

// Two-byte operators as first + 256 * second.
bool punct2(uint32_t pair)
{
    return pair == 15917 || pair == 15677 || pair == 15649 || pair == 15676 || pair == 15678 || pair == 9766
        || pair == 31868 || pair == 11822 || pair == 15659 || pair == 15661 || pair == 15658 || pair == 15663
        || pair == 14906 || pair == 15933;
}

}  // namespace

extern "C" int lex(const unsigned char *in, size_t n, uint64_t *out)
{
    const std::array<uint8_t, 256> t = classes();
    uint32_t h = 2166136261u;
    uint64_t tokens = 0;
    std::array<uint64_t, 8> counts{};
    size_t pos = 0;
    while (pos < n) {
        unsigned c = in[pos];
        unsigned cls = t[c];
        size_t start = pos;
        int kind;
        if (cls == C_SPACE) { ++pos; continue; }
        if (c == '/' && pos + 1 < n && in[pos + 1] == '/') {
            while (pos < n && in[pos] != '\n') ++pos;
            kind = K_COMMENT;
        } else if (cls == C_ALPHA) {
            ++pos;
            while (pos < n && (t[in[pos]] & (C_ALPHA | C_DIGIT))) ++pos;
            kind = keyword(in + start, pos - start) ? K_KEYWORD : K_IDENT;
        } else if (cls == C_DIGIT) {
            kind = K_INT;
            while (pos < n && t[in[pos]] == C_DIGIT) ++pos;
            if (pos + 1 < n && in[pos] == '.' && t[in[pos + 1]] == C_DIGIT) {
                pos += 2;
                while (pos < n && t[in[pos]] == C_DIGIT) ++pos;
                kind = K_FLOAT;
            }
            if (pos < n && (in[pos] | 32) == 'e') {
                size_t q = pos + 1;
                if (q < n && (in[q] == '+' || in[q] == '-')) ++q;
                if (q < n && t[in[q]] == C_DIGIT) {
                    pos = q;
                    while (pos < n && t[in[pos]] == C_DIGIT) ++pos;
                    kind = K_FLOAT;
                }
            }
            while (pos < n && (t[in[pos]] & (C_ALPHA | C_DIGIT))) ++pos;
        } else if (c == '"') {
            ++pos;
            for (;;) {
                if (pos >= n || in[pos] == '\n') { out[0] = start; return 1; }
                unsigned d = in[pos++];
                if (d == '"') break;
                if (d == '\\') {
                    if (pos >= n || in[pos] == '\n') { out[0] = start; return 1; }
                    ++pos;
                }
            }
            kind = K_STRING;
        } else {
            if (pos + 1 < n && punct2(c + 256u * in[pos + 1])) pos += 2;
            else if (cls == C_PUNCT) ++pos;
            else { out[0] = start; return 1; }
            kind = K_PUNCT;
        }
        ++tokens;
        ++counts[kind];
        h = (h ^ uint32_t(kind)) * 16777619u;
        h = (h ^ uint32_t(start)) * 16777619u;
        h = (h ^ uint32_t(pos - start)) * 16777619u;
    }
    out[0] = tokens;
    out[1] = h;
    for (int k = 1; k <= 7; ++k) out[k + 1] = counts[k];
    return 0;
}
