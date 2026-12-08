/* Thompson NFA simulation, lazily built DFA, and source lexer (README.md). */
#include "native.h"
#include <stdlib.h>
#include <string.h>

enum { OP_MATCH, OP_RANGE, OP_SPLIT, OP_JMP };
#define DFA_LIMIT 10000

typedef struct {
    uint32_t n, start;
    uint8_t *op, *lo, *hi;
    uint32_t *x, *y;
    uint32_t *mark, gen;   /* visited marks of the current closure */
    uint32_t *stack;
} nfa_t;

static int load(nfa_t *m, const unsigned char *p, size_t len)
{
    memset(m, 0, sizeof *m);
    if (len < 8 || memcmp(p, "ZRX1", 4)) return -1;
    m->n = (uint32_t)p[4] | (uint32_t)p[5] << 8;
    m->start = (uint32_t)p[6] | (uint32_t)p[7] << 8;
    if (!m->n || m->start >= m->n || len != 8 + (size_t)m->n * 8) return -1;
    m->op = malloc(m->n * 3);
    m->x = malloc(m->n * 4 * sizeof(uint32_t));
    if (!m->op || !m->x) return -1;
    m->lo = m->op + m->n;
    m->hi = m->lo + m->n;
    m->y = m->x + m->n;
    m->mark = m->y + m->n;
    m->stack = m->mark + m->n;
    for (uint32_t i = 0; i < m->n; ++i) {
        const unsigned char *q = p + 8 + (size_t)i * 8;
        m->op[i] = q[0];
        m->lo[i] = q[1];
        m->hi[i] = q[2];
        m->x[i] = (uint32_t)q[4] | (uint32_t)q[5] << 8;
        m->y[i] = (uint32_t)q[6] | (uint32_t)q[7] << 8;
        m->mark[i] = 0;
        if (m->op[i] > OP_JMP || m->x[i] >= m->n || m->y[i] >= m->n) return -1;
    }
    return 0;
}

static void unload(nfa_t *m)
{
    free(m->op);
    free(m->x);
}

static void next_gen(nfa_t *m)
{
    if (++m->gen == 0) {
        memset(m->mark, 0, m->n * sizeof(uint32_t));
        m->gen = 1;
    }
}

/* Add the closure of s to list (RANGE and MATCH states only); returns the new length. */
static uint32_t add(nfa_t *m, uint32_t s, uint32_t *list, uint32_t len)
{
    /* Marking on push keeps every state on the stack at most once. */
    uint32_t top = 0;
    if (m->mark[s] == m->gen) return len;
    m->mark[s] = m->gen;
    m->stack[top++] = s;
    while (top) {
        s = m->stack[--top];
        uint32_t succ[2], count = 0;
        switch (m->op[s]) {
        case OP_SPLIT: succ[count++] = m->x[s]; succ[count++] = m->y[s]; break;
        case OP_JMP: succ[count++] = m->x[s]; break;
        default: list[len++] = s; break;
        }
        for (uint32_t i = 0; i < count; ++i)
            if (m->mark[succ[i]] != m->gen) { m->mark[succ[i]] = m->gen; m->stack[top++] = succ[i]; }
    }
    return len;
}

int rx_nfa(const unsigned char *prog, size_t prog_len, const unsigned char *in, size_t n, uint64_t *out)
{
    nfa_t m;
    if (load(&m, prog, prog_len)) { unload(&m); return -1; }
    uint32_t *cur = malloc(m.n * sizeof(uint32_t)), *nxt = malloc(m.n * sizeof(uint32_t));
    if (!cur || !nxt) { free(cur); free(nxt); unload(&m); return -1; }
    uint64_t lines = 0, matched = 0, linesum = 0, steps = 0;
    size_t pos = 0;
    while (pos < n) {
        ++lines;
        next_gen(&m);
        uint32_t len = add(&m, m.start, cur, 0);
        int accept = 0;
        for (uint32_t i = 0; i < len; ++i) accept |= m.op[cur[i]] == OP_MATCH;
        while (pos < n && in[pos] != '\n' && !accept) {
            unsigned c = in[pos++];
            next_gen(&m);
            uint32_t next_len = 0;
            for (uint32_t i = 0; i < len; ++i) {
                uint32_t s = cur[i];
                if (m.op[s] != OP_RANGE) continue;
                ++steps;
                if (m.lo[s] <= c && c <= m.hi[s]) next_len = add(&m, m.x[s], nxt, next_len);
            }
            next_len = add(&m, m.start, nxt, next_len);
            for (uint32_t i = 0; i < next_len; ++i) accept |= m.op[nxt[i]] == OP_MATCH;
            uint32_t *t = cur; cur = nxt; nxt = t;
            len = next_len;
        }
        if (accept) { ++matched; linesum += lines; }
        const unsigned char *nl = pos < n ? memchr(in + pos, '\n', n - pos) : NULL;
        pos = nl ? (size_t)(nl - in) + 1 : n;
    }
    out[0] = lines; out[1] = matched; out[2] = linesum; out[3] = steps;
    free(cur); free(nxt); unload(&m);
    return 0;
}

typedef struct {
    int32_t *trans;        /* states * 256, -1 = not built yet */
    uint32_t *offset;      /* states + 1 offsets into members */
    uint32_t *members;
    uint8_t *accept;
    int32_t *table;        /* open addressing, 2 * DFA_LIMIT slots */
    uint32_t count, used;
} dfa_t;

static int cmp_u32(const void *a, const void *b)
{
    uint32_t x = *(const uint32_t *)a, y = *(const uint32_t *)b;
    return (x > y) - (x < y);
}

/* Intern the sorted set; returns its state id or -1 at the limit. */
static int32_t intern(dfa_t *d, const nfa_t *m, uint32_t *set, uint32_t len)
{
    qsort(set, len, sizeof *set, cmp_u32);
    uint32_t h = 2166136261u;
    for (uint32_t i = 0; i < len; ++i) h = (h ^ set[i]) * 16777619u;
    for (uint32_t slot = h % (2 * DFA_LIMIT);; slot = (slot + 1) % (2 * DFA_LIMIT)) {
        int32_t id = d->table[slot];
        if (id < 0) {
            if (d->count == DFA_LIMIT) return -1;
            id = (int32_t)d->count++;
            d->table[slot] = id;
            memcpy(d->members + d->used, set, len * sizeof *set);
            d->used += len;
            d->offset[id + 1] = d->used;
            uint8_t acc = 0;
            for (uint32_t i = 0; i < len; ++i) acc |= m->op[set[i]] == OP_MATCH;
            d->accept[id] = acc;
            for (int c = 0; c < 256; ++c) d->trans[(size_t)id * 256 + c] = -1;
            return id;
        }
        uint32_t a = d->offset[id], b = d->offset[id + 1];
        if (b - a == len && !memcmp(d->members + a, set, len * sizeof *set)) return id;
    }
}

int rx_dfa(const unsigned char *prog, size_t prog_len, const unsigned char *in, size_t n, uint64_t *out)
{
    nfa_t m;
    dfa_t d = {0};
    int rc = -1;
    uint32_t *set = NULL;
    if (load(&m, prog, prog_len)) goto done;
    set = malloc(m.n * sizeof *set);
    d.trans = malloc((size_t)DFA_LIMIT * 256 * sizeof *d.trans);
    d.offset = malloc((DFA_LIMIT + 1) * sizeof *d.offset);
    d.members = malloc((size_t)DFA_LIMIT * m.n * sizeof *d.members);
    d.accept = malloc(DFA_LIMIT);
    d.table = malloc(2 * DFA_LIMIT * sizeof *d.table);
    if (!set || !d.trans || !d.offset || !d.members || !d.accept || !d.table) goto done;
    memset(d.table, 0xff, 2 * DFA_LIMIT * sizeof *d.table);
    d.offset[0] = 0;
    next_gen(&m);
    int32_t initial = intern(&d, &m, set, add(&m, m.start, set, 0));
    uint64_t lines = 0, matched = 0, linesum = 0;
    size_t pos = 0;
    while (pos < n) {
        ++lines;
        int32_t s = initial;
        while (pos < n && in[pos] != '\n' && !d.accept[s]) {
            unsigned c = in[pos++];
            int32_t t = d.trans[(size_t)s * 256 + c];
            if (t < 0) {
                next_gen(&m);
                uint32_t len = 0;
                for (uint32_t i = d.offset[s]; i < d.offset[s + 1]; ++i) {
                    uint32_t q = d.members[i];
                    if (m.op[q] == OP_RANGE && m.lo[q] <= c && c <= m.hi[q]) len = add(&m, m.x[q], set, len);
                }
                len = add(&m, m.start, set, len);
                t = intern(&d, &m, set, len);
                if (t < 0) goto done;
                d.trans[(size_t)s * 256 + c] = t;
            }
            s = t;
        }
        if (d.accept[s]) { ++matched; linesum += lines; }
        const unsigned char *nl = pos < n ? memchr(in + pos, '\n', n - pos) : NULL;
        pos = nl ? (size_t)(nl - in) + 1 : n;
    }
    out[0] = lines; out[1] = matched; out[2] = linesum; out[3] = d.count;
    rc = 0;
done:
    free(set); free(d.trans); free(d.offset); free(d.members); free(d.accept); free(d.table);
    unload(&m);
    return rc;
}

/* --- Lexer --------------------------------------------------------------- */

enum { K_IDENT = 1, K_KEYWORD, K_INT, K_FLOAT, K_STRING, K_PUNCT, K_COMMENT };
/* Byte classes: 1 identifier start, 2 digit, 4 whitespace, 8 single-byte punctuation. */
enum { C_ALPHA = 1, C_DIGIT = 2, C_SPACE = 4, C_PUNCT = 8 };

static void classes(uint8_t t[256])
{
    memset(t, 0, 256);
    for (int c = 'A'; c <= 'Z'; ++c) t[c] = t[c + 32] = C_ALPHA;
    t['_'] = C_ALPHA;
    for (int c = '0'; c <= '9'; ++c) t[c] = C_DIGIT;
    t[' '] = t['\t'] = t['\r'] = t['\n'] = C_SPACE;
    for (const char *p = "{}()[],;:.+-*/%<>=!&|^~?@#"; *p; ++p) t[(unsigned char)*p] = C_PUNCT;
}

/* Keywords packed little-endian into an integer (all are at most 6 bytes). */
static int keyword(const unsigned char *s, size_t len)
{
    if (len > 6) return 0;
    uint64_t w = 0;
    for (size_t i = len; i-- > 0;) w = w * 256 + s[i];
    return w == 28262 || w == 7628140 || w == 7632237 || w == 26217 || w == 1702063205 || w == 435610544247
        || w == 7499622 || w == 28265 || w == 121437875889522 || w == 127970521019507 || w == 1819043171
        || w == 1702195828 || w == 435728179558 || w == 1819047278 || w == 448345170285 || w == 500186443369;
}

/* Two-byte operators as first + 256 * second. */
static int punct2(uint32_t pair)
{
    return pair == 15917 || pair == 15677 || pair == 15649 || pair == 15676 || pair == 15678 || pair == 9766
        || pair == 31868 || pair == 11822 || pair == 15659 || pair == 15661 || pair == 15658 || pair == 15663
        || pair == 14906 || pair == 15933;
}

int lex(const unsigned char *in, size_t n, uint64_t *out)
{
    uint8_t t[256];
    classes(t);
    uint32_t h = 2166136261u;
    uint64_t tokens = 0, counts[8] = {0};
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
        h = (h ^ (uint32_t)kind) * 16777619u;
        h = (h ^ (uint32_t)start) * 16777619u;
        h = (h ^ (uint32_t)(pos - start)) * 16777619u;
    }
    out[0] = tokens;
    out[1] = h;
    for (int k = 1; k <= 7; ++k) out[k + 1] = counts[k];
    return 0;
}
