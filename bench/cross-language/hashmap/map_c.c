#define _XOPEN_SOURCE 700
#include <inttypes.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <time.h>

enum { KEY_BYTES = 8, KEY_COUNT = 2048, CAPACITY = 4096 };

typedef struct {
    unsigned char key[KEY_BYTES];
    uint64_t value;
} entry_t;

typedef struct {
    entry_t entries[KEY_COUNT];
    uint32_t buckets[CAPACITY];
    size_t len;
} map_t;

static void key_for(unsigned char key[KEY_BYTES], uint32_t n)
{
    static const char digits[] = "0123456789abcdef";
    for (unsigned i = 0; i < KEY_BYTES; ++i)
        key[i] = (unsigned char)digits[(n >> ((7u - i) * 4u)) & 15u];
}

static uint64_t hash_key(const unsigned char key[KEY_BYTES])
{
    uint64_t h = UINT64_C(14695981039346656037);
    for (size_t i = 0; i < KEY_BYTES; ++i)
        h = (h ^ key[i]) * UINT64_C(1099511628211);
    return h;
}

static size_t index_of(const map_t *map, const unsigned char key[KEY_BYTES])
{
    size_t slot = (size_t)(hash_key(key) % CAPACITY);
    for (size_t probes = 0; probes < CAPACITY; ++probes) {
        uint32_t entry = map->buckets[slot];
        if (!entry) return SIZE_MAX;
        if (memcmp(map->entries[entry - 1].key, key, KEY_BYTES) == 0) return entry - 1;
        slot = (slot + 1) % CAPACITY;
    }
    return SIZE_MAX;
}

static bool insert(map_t *map, const unsigned char key[KEY_BYTES], uint64_t value)
{
    if (map->len == KEY_COUNT) return false;
    size_t slot = (size_t)(hash_key(key) % CAPACITY);
    for (size_t probes = 0; probes < CAPACITY; ++probes) {
        uint32_t entry = map->buckets[slot];
        if (!entry) {
            memcpy(map->entries[map->len].key, key, KEY_BYTES);
            map->entries[map->len].value = value;
            map->buckets[slot] = (uint32_t)++map->len;
            return true;
        }
        if (memcmp(map->entries[entry - 1].key, key, KEY_BYTES) == 0) return false;
        slot = (slot + 1) % CAPACITY;
    }
    return false;
}

static uint32_t fingerprint(const map_t *map)
{
    uint32_t sum = 0;
    for (size_t i = 0; i < map->len; ++i) {
        uint32_t h = 2166136261u;
        for (size_t j = 0; j < KEY_BYTES; ++j)
            h = (h ^ map->entries[i].key[j]) * 16777619u;
        sum += h ^ (uint32_t)map->entries[i].value;
    }
    return sum;
}

static uint64_t clock_ns(void)
{
    struct timespec t;
    if (clock_gettime(CLOCK_MONOTONIC, &t) != 0) return 0;
    return (uint64_t)t.tv_sec * UINT64_C(1000000000) + (uint64_t)t.tv_nsec;
}

int main(void)
{
    unsigned char keys[2 * KEY_COUNT][KEY_BYTES];
    size_t ranks[KEY_COUNT / 2];
    map_t map = {0};
    for (uint32_t i = 0; i < 2 * KEY_COUNT; ++i) key_for(keys[i], i);
    uint32_t random = 1;
    unsigned bands = 0;
    for (size_t bound = 1; bound <= KEY_COUNT; bound *= 2) ++bands;
    for (size_t i = 0; i < KEY_COUNT / 2; ++i) {
        random = random * 1664525u + 1013904223u;
        unsigned band = (random >> 8) % bands;
        random = random * 1664525u + 1013904223u;
        size_t width = (size_t)1 << band;
        ranks[i] = (width - 1 + (random >> 8) % width) % KEY_COUNT;
    }
    for (size_t i = 0; i < KEY_COUNT; ++i)
        if (!insert(&map, keys[i], i + 1)) return 1;
    uint32_t before = fingerprint(&map);
    uint32_t result = 0;
    uint64_t start = clock_ns();
    for (size_t i = 0; i < KEY_COUNT; ++i) {
        size_t rank = ranks[i / 2];
        if (i % 2 == 0) {
            size_t pos = index_of(&map, keys[rank]);
            if (pos == SIZE_MAX) return 1;
            result += (uint32_t)map.entries[pos].value;
        } else if (index_of(&map, keys[KEY_COUNT + rank]) == SIZE_MAX) {
            ++result;
        }
    }
    uint64_t end = clock_ns();
    if (!start || end <= start || map.len != KEY_COUNT) return 1;
    printf("{\"result\":%" PRIu32 ",\"fingerprint\":%" PRIu32
           ",\"initial_fingerprint\":%" PRIu32 ",\"ns\":%" PRIu64 "}\n",
           result, fingerprint(&map), before, end - start);
    return 0;
}
