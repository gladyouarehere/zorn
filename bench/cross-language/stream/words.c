#define _XOPEN_SOURCE 700
#include "native.h"
#include "../word_count/utf8.h"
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
int words(const unsigned char *data, size_t size, FILE *out) {
    struct table table = {0};
    size_t start = 0, pos = 0;
    int status = 0;
    while (pos < size) {
        uint32_t c;
        size_t width = decode(data + pos, size - pos, &c);
        if (!width) { status = 3; goto done; }
        if (whitespace(c)) {
            add(&table, data + start, pos - start);
            start = pos + width;
        }
        pos += width;
    }
    add(&table, data + start, pos - start);
    if (table.size > 1) qsort(table.entries, table.size, sizeof(*table.entries), compare);
    for (size_t i = 0; i < table.size; ++i) {
        const struct entry *entry = &table.entries[i];
        fwrite(entry->word, 1, entry->len, out);
        fprintf(out, "\t%" PRIu64 "\n", entry->count);
    }
done:
    free(table.entries);
    free(table.slots);
    return status;
}
