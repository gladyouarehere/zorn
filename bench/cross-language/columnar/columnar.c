/* Columnar query benchmark: C reference port. See README.md for the contract.
 * usage: columnar ROWS MODE WARMUP ITERATIONS   (MODE 0 filter, 1 aggregate, 2 join) */
#define _XOPEN_SOURCE 700
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

#define GROUPS 65536u
#define KEY_MULTIPLIER 0x2545F491u
#define HASH_MULTIPLIER 0x9E3779B1u
#define FNV_BASIS 2166136261u
#define FNV_PRIME 16777619u

typedef struct {
    uint32_t n, m;
    uint32_t *cust, *grp, *quantity, *price, *discount, *date, *dkey, *region;
} table_t;

typedef struct {
    uint32_t *data;
    size_t len, cap;
} vec_t;

typedef struct {
    uint64_t count, total;
    uint32_t digest;
} result_t;

static void fail(const char *what) {
    fprintf(stderr, "columnar: %s\n", what);
    exit(2);
}

static void *xcalloc(size_t n, size_t size) {
    void *p = calloc(n ? n : 1, size);
    if (!p)
        fail("out of memory");
    return p;
}

static void push(vec_t *v, uint32_t x) {
    if (v->len == v->cap) {
        v->cap = v->cap ? v->cap * 2 : 16;
        v->data = realloc(v->data, v->cap * sizeof *v->data);
        if (!v->data)
            fail("out of memory");
    }
    v->data[v->len++] = x;
}

static uint64_t now_ns(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint64_t)t.tv_sec * UINT64_C(1000000000) + (uint64_t)t.tv_nsec;
}

static uint32_t next(uint32_t *x) {
    *x ^= *x << 13;
    *x ^= *x >> 17;
    *x ^= *x << 5;
    return *x;
}

static uint32_t fold(uint32_t h, uint32_t v) { return (h ^ v) * FNV_PRIME; }

static uint32_t bits_for(uint32_t cap) {
    uint32_t bits = 0;
    while ((1u << bits) < cap)
        bits++;
    return bits;
}

static uint32_t capacity(uint32_t entries) {
    uint32_t cap = 1;
    while (cap < 2 * entries)
        cap *= 2;
    return cap;
}

static uint32_t slot_of(uint32_t key, uint32_t bits) {
    return bits ? (key * HASH_MULTIPLIER) >> (32 - bits) : 0;
}

static void generate(table_t *t, uint32_t n) {
    t->n = n;
    t->m = n / 8 ? n / 8 : 1;
    uint32_t *cols[8];
    for (int i = 0; i < 8; i++)
        cols[i] = xcalloc(i < 6 ? n : t->m, sizeof(uint32_t));
    t->cust = cols[0], t->grp = cols[1], t->quantity = cols[2], t->price = cols[3];
    t->discount = cols[4], t->date = cols[5], t->dkey = cols[6], t->region = cols[7];
    uint32_t x = 2463534242u, domain = t->m + t->m / 4;
    for (uint32_t j = 0; j < t->m; j++) {
        t->dkey[j] = (j * KEY_MULTIPLIER) & 0x7FFFFFFFu;
        t->region[j] = next(&x) % 25;
    }
    for (uint32_t i = 0; i < n; i++) {
        t->cust[i] = ((next(&x) % domain) * KEY_MULTIPLIER) & 0x7FFFFFFFu;
        t->grp[i] = (next(&x) % GROUPS) * 7919 + 1;
        t->quantity[i] = next(&x) % 50 + 1;
        t->price[i] = next(&x) % 100000 + 100;
        t->discount[i] = next(&x) % 11;
        t->date[i] = next(&x) % 2557;
    }
}

static uint32_t revenue(const table_t *t, uint32_t i) { return t->price[i] * (100 - t->discount[i]); }

static result_t filter(const table_t *t) {
    vec_t sel = {0};
    for (uint32_t i = 0; i < t->n; i++)
        if (t->date[i] >= 365 && t->date[i] < 1460 && t->discount[i] >= 2 && t->discount[i] <= 8 &&
            t->quantity[i] < 30)
            push(&sel, i);
    result_t r = {sel.len, 0, 0};
    for (size_t k = 0; k < sel.len; k++) {
        uint32_t i = sel.data[k], rev = revenue(t, i);
        r.total += rev;
        r.digest += fold(fold(FNV_BASIS, i), rev);
    }
    free(sel.data);
    return r;
}

static result_t aggregate(const table_t *t) {
    uint32_t cap = capacity(t->n < GROUPS ? t->n : GROUPS), bits = bits_for(cap), mask = cap - 1;
    uint32_t *slots = xcalloc(cap, sizeof *slots);
    vec_t key = {0}, count = {0}, qty = {0}, low = {0}, high = {0};
    uint64_t *sum = NULL;
    size_t sum_cap = 0;
    for (uint32_t i = 0; i < t->n; i++) {
        uint32_t k = t->grp[i], s = slot_of(k, bits), g;
        while ((g = slots[s]) && key.data[g - 1] != k)
            s = (s + 1) & mask;
        uint32_t rev = revenue(t, i), p = t->price[i];
        if (!g) {
            slots[s] = (uint32_t)key.len + 1;
            push(&key, k), push(&count, 1), push(&qty, t->quantity[i]), push(&low, p), push(&high, p);
            if (sum_cap == key.len - 1) {
                sum_cap = sum_cap ? sum_cap * 2 : 16;
                if (!(sum = realloc(sum, sum_cap * sizeof *sum)))
                    fail("out of memory");
            }
            sum[key.len - 1] = rev;
        } else {
            g--;
            count.data[g]++;
            qty.data[g] += t->quantity[i];
            sum[g] += rev;
            if (p < low.data[g])
                low.data[g] = p;
            if (p > high.data[g])
                high.data[g] = p;
        }
    }
    result_t r = {key.len, 0, 0};
    for (size_t g = 0; g < key.len; g++) {
        uint32_t h = fold(fold(fold(FNV_BASIS, key.data[g]), count.data[g]), qty.data[g]);
        h = fold(fold(h, (uint32_t)sum[g]), (uint32_t)(sum[g] >> 32));
        r.digest += fold(fold(h, low.data[g]), high.data[g]);
        r.total += sum[g];
    }
    free(slots), free(key.data), free(count.data), free(qty.data), free(low.data), free(high.data), free(sum);
    return r;
}

static result_t join(const table_t *t) {
    uint32_t cap = capacity(t->m), bits = bits_for(cap), mask = cap - 1;
    uint32_t *slots = xcalloc(cap, sizeof *slots);
    for (uint32_t j = 0; j < t->m; j++) {
        uint32_t s = slot_of(t->dkey[j], bits);
        while (slots[s])
            s = (s + 1) & mask;
        slots[s] = j + 1;
    }
    vec_t left = {0}, right = {0};
    for (uint32_t i = 0; i < t->n; i++) {
        uint32_t k = t->cust[i], s = slot_of(k, bits), e;
        while ((e = slots[s])) {
            if (t->dkey[e - 1] == k) {
                push(&left, i), push(&right, e - 1);
                break;
            }
            s = (s + 1) & mask;
        }
    }
    result_t r = {left.len, 0, 0};
    for (size_t k = 0; k < left.len; k++) {
        uint32_t i = left.data[k], j = right.data[k], region = t->region[j];
        r.total += (uint64_t)revenue(t, i) * (region + 1);
        r.digest += fold(fold(fold(FNV_BASIS, i), j), region);
    }
    free(slots), free(left.data), free(right.data);
    return r;
}

static uint32_t arg(const char *s, uint32_t max) {
    char *end;
    unsigned long v = strtoul(s, &end, 10);
    if (*s < '0' || *s > '9' || *end || v > max)
        fail("usage: columnar ROWS MODE WARMUP ITERATIONS");
    return (uint32_t)v;
}

int main(int argc, char **argv) {
    if (argc != 5)
        fail("usage: columnar ROWS MODE WARMUP ITERATIONS");
    uint32_t n = arg(argv[1], 1u << 24), mode = arg(argv[2], 2), warmup = arg(argv[3], 1000),
             iterations = arg(argv[4], 1000);
    if (!n)
        fail("ROWS must be positive");
    static const char *names[] = {"filter", "aggregate", "join"};
    result_t (*const run[])(const table_t *) = {filter, aggregate, join};
    table_t t;
    uint64_t start = now_ns();
    generate(&t, n);
    uint64_t generate_ns = now_ns() - start;
    result_t *results = xcalloc(iterations, sizeof *results);
    uint64_t *elapsed = xcalloc(iterations, sizeof *elapsed);
    for (uint32_t k = 0; k < warmup; k++)
        (void)run[mode](&t);
    for (uint32_t k = 0; k < iterations; k++) {
        start = now_ns();
        results[k] = run[mode](&t);
        elapsed[k] = now_ns() - start;
    }
    printf("{\"rows\":%" PRIu32 ",\"mode\":\"%s\",\"generate_ns\":%" PRIu64, n, names[mode], generate_ns);
    const char *fields[] = {"elapsed_ns", "counts", "totals", "digests"};
    for (int f = 0; f < 4; f++) {
        printf(",\"%s\":[", fields[f]);
        for (uint32_t k = 0; k < iterations; k++) {
            uint64_t v = f == 0 ? elapsed[k] : f == 1 ? results[k].count : f == 2 ? results[k].total : results[k].digest;
            printf("%s%" PRIu64, k ? "," : "", v);
        }
        putchar(']');
    }
    puts("}");
    free(results), free(elapsed);
    uint32_t *cols[] = {t.cust, t.grp, t.quantity, t.price, t.discount, t.date, t.dkey, t.region};
    for (int i = 0; i < 8; i++)
        free(cols[i]);
    return 0;
}
