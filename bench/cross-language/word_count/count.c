#define _XOPEN_SOURCE 700
#include "utf8.h"
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

struct entry { const unsigned char *word; size_t len; uint64_t count, hash; };
struct table { struct entry *entries; size_t size, capacity; size_t *slots, nslots; };
static void fail(void) { fputs("word-count: invalid input or I/O error\n", stderr); exit(1); }
static uint64_t hash_word(const unsigned char *p, size_t n) {
    uint64_t h = UINT64_C(14695981039346656037);
    for (size_t i = 0; i < n; ++i) h = (h ^ p[i]) * UINT64_C(1099511628211);
    return h;
}
static void grow(struct table *t) {
    size_t n = t->nslots ? t->nslots * 2 : 16;
    size_t *slots = calloc(n, sizeof(*slots));
    if (!slots) fail();
    for (size_t i = 0; i < t->size; ++i) {
        size_t slot = t->entries[i].hash & (n - 1);
        while (slots[slot]) slot = (slot + 1) & (n - 1);
        slots[slot] = i + 1;
    }
    free(t->slots); t->slots = slots; t->nslots = n;
}
static void add(struct table *t, const unsigned char *word, size_t len) {
    if (!len) return;
    if (t->size + 1 > t->nslots / 2) grow(t);
    uint64_t hash = hash_word(word, len);
    size_t slot = hash & (t->nslots - 1);
    while (t->slots[slot]) {
        struct entry *e = &t->entries[t->slots[slot] - 1];
        if (e->hash == hash && e->len == len && !memcmp(e->word, word, len)) { ++e->count; return; }
        slot = (slot + 1) & (t->nslots - 1);
    }
    if (t->size == t->capacity) {
        size_t capacity = t->capacity ? t->capacity * 2 : 16;
        struct entry *entries = realloc(t->entries, capacity * sizeof(*entries));
        if (!entries) fail();
        t->entries = entries; t->capacity = capacity;
    }
    t->entries[t->size] = (struct entry){word, len, 1, hash};
    t->slots[slot] = ++t->size;
}
static int compare(const void *a, const void *b) {
    const struct entry *x = a, *y = b;
    size_t len = x->len < y->len ? x->len : y->len;
    int result = memcmp(x->word, y->word, len);
    return result ? result : (x->len > y->len) - (x->len < y->len);
}
int main(int argc, char **argv) {
    if (argc != 2) fail();
    FILE *f = fopen(argv[1], "rb");
    if (!f || fseek(f, 0, SEEK_END)) fail();
    long length = ftell(f);
    if (length < 0 || fseek(f, 0, SEEK_SET)) fail();
    size_t size = (size_t)length;
    unsigned char *data = malloc(size + 1);
    if (!data || fread(data, 1, size, f) != size || fclose(f)) fail();
    struct table t = {0};
    size_t start = 0, pos = 0;
    while (pos < size) {
        uint32_t c;
        size_t width = decode(data + pos, size - pos, &c);
        if (!width) fail();
        if (whitespace(c)) { add(&t, data + start, pos - start); start = pos + width; }
        pos += width;
    }
    add(&t, data + start, pos - start);
    if (t.size > 1) qsort(t.entries, t.size, sizeof(*t.entries), compare);
    for (size_t i = 0; i < t.size; ++i) {
        struct entry *e = &t.entries[i];
        if (fwrite(e->word, 1, e->len, stdout) != e->len || printf("\t%" PRIu64 "\n", e->count) < 0) fail();
    }
    if (fflush(stdout)) fail();
    free(t.entries); free(t.slots); free(data);
    return 0;
}
