/* C reference of the B+ tree key-value and WAL benchmark (see README.md).
 *
 *   btree memory N ROUNDS
 *   btree wal N ROUNDS DIR GROUP
 *
 * Every other implementation is a line-by-line port of this file: the same
 * node layout, split, borrow and merge rules give the same tree shape, which
 * the harness compares across languages. Nodes come from malloc and free. */
#define _XOPEN_SOURCE 700
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#define MAX_KEYS 63
#define MIN_KEYS 31
#define SCAN_LEN 100
#define PAGE 4096
#define RECORD 32
#define TORN 20
#define WAL_MAGIC 0x57414C31u
#define OP_PUT 1u
#define OP_DEL 2u
#define FNV_INIT 2166136261u

typedef struct Node Node;
struct Node {
    int leaf;
    int n;
    uint64_t keys[MAX_KEYS];
    uint64_t vals[MAX_KEYS];
    Node *kids[MAX_KEYS + 1];
    Node *next;
};

typedef struct {
    Node *root;
} Tree;

static void die(const char *what)
{
    fprintf(stderr, "btree: %s\n", what);
    exit(1);
}

static uint64_t now_ns(void)
{
    struct timespec t;
    if (clock_gettime(CLOCK_MONOTONIC, &t) != 0) die("clock_gettime failed");
    return (uint64_t)t.tv_sec * 1000000000u + (uint64_t)t.tv_nsec;
}

static uint64_t key_of(uint64_t i) { return (i * 2654435761u) & 0xffffffffu; }
static uint64_t val_of(uint64_t k) { return k ^ 0x5bd1e995u; }
static uint32_t fnv(uint32_t h, uint64_t x) { return (uint32_t)((h ^ (uint32_t)x) * 16777619u); }

static Node *node_new(int leaf)
{
    Node *n = malloc(sizeof *n);
    if (!n) die("out of memory");
    memset(n, 0, sizeof *n);
    n->leaf = leaf;
    return n;
}

static void tree_init(Tree *t) { t->root = node_new(1); }

static void node_free_all(Node *n)
{
    if (!n->leaf)
        for (int i = 0; i <= n->n; i++) node_free_all(n->kids[i]);
    free(n);
}

static void tree_free(Tree *t)
{
    node_free_all(t->root);
    t->root = NULL;
}

/* First index i with k < keys[i], or n. */
static int child_index(const Node *n, uint64_t k)
{
    int i = 0;
    while (i < n->n && k >= n->keys[i]) i++;
    return i;
}

/* First index i with keys[i] >= k, or n. */
static int lower_bound(const Node *n, uint64_t k)
{
    int i = 0;
    while (i < n->n && n->keys[i] < k) i++;
    return i;
}

static void split_child(Node *parent, int i)
{
    Node *c = parent->kids[i];
    Node *r = node_new(c->leaf);
    uint64_t sep;
    if (c->leaf) {
        /* left keeps 32, right takes 31; the separator is copied up */
        for (int j = 0; j < MAX_KEYS - 32; j++) {
            r->keys[j] = c->keys[32 + j];
            r->vals[j] = c->vals[32 + j];
        }
        r->n = MAX_KEYS - 32;
        c->n = 32;
        r->next = c->next;
        c->next = r;
        sep = r->keys[0];
    } else {
        /* left keeps 31 keys, key 31 moves up, right takes 31 */
        for (int j = 0; j < MAX_KEYS - 32; j++) r->keys[j] = c->keys[32 + j];
        for (int j = 0; j <= MAX_KEYS - 32; j++) r->kids[j] = c->kids[32 + j];
        r->n = MAX_KEYS - 32;
        sep = c->keys[31];
        c->n = 31;
    }
    for (int j = parent->n; j > i; j--) {
        parent->keys[j] = parent->keys[j - 1];
        parent->kids[j + 1] = parent->kids[j];
    }
    parent->keys[i] = sep;
    parent->kids[i + 1] = r;
    parent->n++;
}

/* Inserts or replaces; returns 1 when the key was new. */
static int tree_put(Tree *t, uint64_t k, uint64_t v)
{
    if (t->root->n == MAX_KEYS) {
        Node *r = node_new(0);
        r->kids[0] = t->root;
        t->root = r;
        split_child(r, 0);
    }
    Node *n = t->root;
    for (;;) {
        if (n->leaf) {
            int pos = lower_bound(n, k);
            if (pos < n->n && n->keys[pos] == k) {
                n->vals[pos] = v;
                return 0;
            }
            for (int j = n->n; j > pos; j--) {
                n->keys[j] = n->keys[j - 1];
                n->vals[j] = n->vals[j - 1];
            }
            n->keys[pos] = k;
            n->vals[pos] = v;
            n->n++;
            return 1;
        }
        int i = child_index(n, k);
        if (n->kids[i]->n == MAX_KEYS) {
            split_child(n, i);
            if (k >= n->keys[i]) i++;
        }
        n = n->kids[i];
    }
}

static int tree_get(const Tree *t, uint64_t k, uint64_t *v)
{
    const Node *n = t->root;
    while (!n->leaf) n = n->kids[child_index(n, k)];
    int pos = lower_bound(n, k);
    if (pos < n->n && n->keys[pos] == k) {
        *v = n->vals[pos];
        return 1;
    }
    return 0;
}

static void borrow_left(Node *parent, int i)
{
    Node *l = parent->kids[i - 1], *c = parent->kids[i];
    for (int j = c->n; j > 0; j--) c->keys[j] = c->keys[j - 1];
    if (c->leaf) {
        for (int j = c->n; j > 0; j--) c->vals[j] = c->vals[j - 1];
        c->keys[0] = l->keys[l->n - 1];
        c->vals[0] = l->vals[l->n - 1];
        parent->keys[i - 1] = c->keys[0];
    } else {
        for (int j = c->n + 1; j > 0; j--) c->kids[j] = c->kids[j - 1];
        c->keys[0] = parent->keys[i - 1];
        c->kids[0] = l->kids[l->n];
        parent->keys[i - 1] = l->keys[l->n - 1];
    }
    l->n--;
    c->n++;
}

static void borrow_right(Node *parent, int i)
{
    Node *c = parent->kids[i], *r = parent->kids[i + 1];
    if (c->leaf) {
        c->keys[c->n] = r->keys[0];
        c->vals[c->n] = r->vals[0];
        for (int j = 0; j < r->n - 1; j++) {
            r->keys[j] = r->keys[j + 1];
            r->vals[j] = r->vals[j + 1];
        }
        parent->keys[i] = r->keys[0];
    } else {
        c->keys[c->n] = parent->keys[i];
        c->kids[c->n + 1] = r->kids[0];
        parent->keys[i] = r->keys[0];
        for (int j = 0; j < r->n - 1; j++) r->keys[j] = r->keys[j + 1];
        for (int j = 0; j < r->n; j++) r->kids[j] = r->kids[j + 1];
    }
    c->n++;
    r->n--;
}

/* Merges kids[i + 1] into kids[i] and frees it. */
static void merge(Node *parent, int i)
{
    Node *l = parent->kids[i], *r = parent->kids[i + 1];
    if (l->leaf) {
        for (int j = 0; j < r->n; j++) {
            l->keys[l->n + j] = r->keys[j];
            l->vals[l->n + j] = r->vals[j];
        }
        l->n += r->n;
        l->next = r->next;
    } else {
        l->keys[l->n] = parent->keys[i];
        for (int j = 0; j < r->n; j++) l->keys[l->n + 1 + j] = r->keys[j];
        for (int j = 0; j <= r->n; j++) l->kids[l->n + 1 + j] = r->kids[j];
        l->n += 1 + r->n;
    }
    for (int j = i; j < parent->n - 1; j++) {
        parent->keys[j] = parent->keys[j + 1];
        parent->kids[j + 1] = parent->kids[j + 2];
    }
    parent->n--;
    free(r);
}

/* Gives kids[i] (which has MIN_KEYS) one more key; returns the index of the
 * child that now covers the range kids[i] covered. */
static int fill(Node *parent, int i)
{
    if (i > 0 && parent->kids[i - 1]->n > MIN_KEYS) {
        borrow_left(parent, i);
        return i;
    }
    if (i < parent->n && parent->kids[i + 1]->n > MIN_KEYS) {
        borrow_right(parent, i);
        return i;
    }
    if (i < parent->n) {
        merge(parent, i);
        return i;
    }
    merge(parent, i - 1);
    return i - 1;
}

/* Removes a key; returns 1 when it was present. */
static int tree_del(Tree *t, uint64_t k)
{
    Node *n = t->root;
    int found = 0;
    for (;;) {
        if (n->leaf) {
            int pos = lower_bound(n, k);
            if (pos < n->n && n->keys[pos] == k) {
                for (int j = pos; j < n->n - 1; j++) {
                    n->keys[j] = n->keys[j + 1];
                    n->vals[j] = n->vals[j + 1];
                }
                n->n--;
                found = 1;
            }
            break;
        }
        int i = child_index(n, k);
        if (n->kids[i]->n == MIN_KEYS) i = fill(n, i);
        n = n->kids[i];
    }
    if (!t->root->leaf && t->root->n == 0) {
        Node *old = t->root;
        t->root = old->kids[0];
        free(old);
    }
    return found;
}

/* Folds up to `limit` entries with key >= start into *h; returns the count. */
static uint64_t tree_scan(const Tree *t, uint64_t start, uint64_t limit, uint32_t *h)
{
    const Node *n = t->root;
    while (!n->leaf) n = n->kids[child_index(n, start)];
    int pos = lower_bound(n, start);
    uint64_t seen = 0;
    while (n && seen < limit) {
        if (pos == n->n) {
            n = n->next;
            pos = 0;
            continue;
        }
        *h = fnv(fnv(*h, n->keys[pos]), n->vals[pos]);
        pos++;
        seen++;
    }
    return seen;
}

typedef struct {
    uint64_t height, nodes, leaves, count;
    uint32_t fnv;
} Shape;

static void shape_walk(const Node *n, uint64_t depth, Shape *s)
{
    s->nodes++;
    if (n->leaf) {
        s->leaves++;
        if (depth > s->height) s->height = depth;
        return;
    }
    for (int i = 0; i <= n->n; i++) shape_walk(n->kids[i], depth + 1, s);
}

/* Height, node and leaf counts, and the full-scan digest. */
static Shape tree_shape(const Tree *t)
{
    Shape s = {0, 0, 0, 0, FNV_INIT};
    shape_walk(t->root, 1, &s);
    const Node *n = t->root;
    while (!n->leaf) n = n->kids[0];
    for (; n; n = n->next)
        for (int i = 0; i < n->n; i++) {
            s.fnv = fnv(fnv(s.fnv, n->keys[i]), n->vals[i]);
            s.count++;
        }
    return s;
}

/* ---- output ------------------------------------------------------------- */

static void print_shape(const char *name, Shape s)
{
    printf("\"%s\":{\"height\":%llu,\"nodes\":%llu,\"leaves\":%llu,\"count\":%llu,\"fnv\":%u}", name,
           (unsigned long long)s.height, (unsigned long long)s.nodes, (unsigned long long)s.leaves,
           (unsigned long long)s.count, (unsigned)s.fnv);
}

static int cmp_u64(const void *a, const void *b)
{
    uint64_t x = *(const uint64_t *)a, y = *(const uint64_t *)b;
    return (x > y) - (x < y);
}

/* Nearest-rank percentiles of n > 0 samples; sorts them. */
static void print_latency(const char *name, uint64_t *v, uint64_t n)
{
    qsort(v, n, sizeof *v, cmp_u64);
    printf("\"%s\":{\"p50\":%llu,\"p95\":%llu,\"p99\":%llu,\"max\":%llu}", name,
           (unsigned long long)v[(500 * n + 999) / 1000 - 1], (unsigned long long)v[(950 * n + 999) / 1000 - 1],
           (unsigned long long)v[(990 * n + 999) / 1000 - 1], (unsigned long long)v[n - 1]);
}

/* ---- memory mode ---------------------------------------------------------- */

static void memory_round(uint64_t n, int latency, uint64_t *lat[4])
{
    Tree t;
    tree_init(&t);
    uint64_t ns[5], t0, tick = 0;
    uint64_t scans = n / SCAN_LEN;

    t0 = now_ns();
    for (uint64_t i = 0; i < n; i++) {
        if (latency) tick = now_ns();
        uint64_t k = key_of(i);
        if (!tree_put(&t, k, val_of(k))) die("duplicate insert");
        if (latency) lat[0][i] = now_ns() - tick;
    }
    ns[0] = now_ns() - t0;
    Shape inserted = tree_shape(&t);

    uint64_t hits = 0;
    uint32_t lookup_fnv = FNV_INIT;
    t0 = now_ns();
    for (uint64_t j = 0; j < n; j++) {
        if (latency) tick = now_ns();
        uint64_t k = j % 4 == 3 ? key_of(n + j) : key_of(j), v;
        if (tree_get(&t, k, &v)) {
            hits++;
            lookup_fnv = fnv(lookup_fnv, v);
        }
        if (latency) lat[1][j] = now_ns() - tick;
    }
    ns[1] = now_ns() - t0;

    uint64_t entries = 0;
    uint32_t scan_fnv = FNV_INIT;
    t0 = now_ns();
    for (uint64_t j = 0; j < scans; j++) {
        if (latency) tick = now_ns();
        entries += tree_scan(&t, key_of(j * 7919 % n), SCAN_LEN, &scan_fnv);
        if (latency) lat[2][j] = now_ns() - tick;
    }
    ns[2] = now_ns() - t0;

    uint32_t full_fnv = FNV_INIT;
    t0 = now_ns();
    uint64_t full = tree_scan(&t, 0, UINT64_MAX, &full_fnv);
    ns[3] = now_ns() - t0;

    uint64_t removed = 0;
    t0 = now_ns();
    for (uint64_t j = 0; j < n; j += 2) {
        if (latency) tick = now_ns();
        removed += (uint64_t)tree_del(&t, key_of(j));
        if (latency) lat[3][j / 2] = now_ns() - tick;
    }
    ns[4] = now_ns() - t0;
    Shape deleted = tree_shape(&t);
    tree_free(&t);

    printf("{\"ns\":{\"insert\":%llu,\"lookup\":%llu,\"scan\":%llu,\"full_scan\":%llu,\"delete\":%llu},\"check\":{",
           (unsigned long long)ns[0], (unsigned long long)ns[1], (unsigned long long)ns[2],
           (unsigned long long)ns[3], (unsigned long long)ns[4]);
    print_shape("inserted", inserted);
    printf(",\"lookup\":{\"hits\":%llu,\"fnv\":%u},\"scan\":{\"scans\":%llu,\"entries\":%llu,\"fnv\":%u},"
           "\"full_scan\":{\"count\":%llu,\"fnv\":%u},\"delete\":{\"removed\":%llu},",
           (unsigned long long)hits, (unsigned)lookup_fnv, (unsigned long long)scans, (unsigned long long)entries,
           (unsigned)scan_fnv, (unsigned long long)full, (unsigned)full_fnv, (unsigned long long)removed);
    print_shape("deleted", deleted);
    printf("}");
    if (latency) {
        printf(",\"latency\":{");
        print_latency("insert", lat[0], n);
        printf(",");
        print_latency("lookup", lat[1], n);
        printf(",");
        print_latency("scan", lat[2], scans);
        printf(",");
        print_latency("delete", lat[3], (n + 1) / 2);
        printf("}");
    }
    printf("}");
}

/* ---- WAL mode ------------------------------------------------------------- */

typedef struct {
    int fd;
    uint64_t group;
    unsigned char page[PAGE];
    size_t used;
    uint64_t records, bytes, fsyncs;
    uint64_t *sync_lat;
} Wal;

static void put32(unsigned char *p, uint32_t x)
{
    for (int i = 0; i < 4; i++) p[i] = (unsigned char)(x >> (8 * i));
}

static void put64(unsigned char *p, uint64_t x)
{
    for (int i = 0; i < 8; i++) p[i] = (unsigned char)(x >> (8 * i));
}

static uint32_t get32(const unsigned char *p)
{
    uint32_t x = 0;
    for (int i = 0; i < 4; i++) x |= (uint32_t)p[i] << (8 * i);
    return x;
}

static uint64_t get64(const unsigned char *p)
{
    uint64_t x = 0;
    for (int i = 0; i < 8; i++) x |= (uint64_t)p[i] << (8 * i);
    return x;
}

static uint32_t record_check(uint32_t op, uint64_t k, uint64_t v, uint32_t seq)
{
    uint32_t h = FNV_INIT;
    h = fnv(h, WAL_MAGIC);
    h = fnv(h, op);
    h = fnv(h, k & 0xffffffffu);
    h = fnv(h, k >> 32);
    h = fnv(h, v & 0xffffffffu);
    h = fnv(h, v >> 32);
    return fnv(h, seq);
}

static void encode(unsigned char *p, uint32_t op, uint64_t k, uint64_t v, uint32_t seq)
{
    put32(p, WAL_MAGIC);
    put32(p + 4, op);
    put64(p + 8, k);
    put64(p + 16, v);
    put32(p + 24, seq);
    put32(p + 28, record_check(op, k, v, seq));
}

static void write_all(int fd, const unsigned char *p, size_t len)
{
    while (len > 0) {
        ssize_t w = write(fd, p, len);
        if (w < 0 && errno == EINTR) continue;
        if (w <= 0) die("WAL write failed");
        p += w;
        len -= (size_t)w;
    }
}

static void wal_flush(Wal *w)
{
    write_all(w->fd, w->page, w->used);
    w->bytes += w->used;
    w->used = 0;
}

static void wal_sync(Wal *w, int latency)
{
    uint64_t tick = latency ? now_ns() : 0;
    wal_flush(w);
    if (fdatasync(w->fd) != 0) die("fdatasync failed");
    if (latency) w->sync_lat[w->fsyncs] = now_ns() - tick;
    w->fsyncs++;
}

static void wal_append(Wal *w, uint32_t op, uint64_t k, uint64_t v, int latency)
{
    encode(w->page + w->used, op, k, v, (uint32_t)w->records);
    w->used += RECORD;
    w->records++;
    if (w->used == PAGE) wal_flush(w);
    if (w->group && w->records % w->group == 0) wal_sync(w, latency);
}

static Shape recover(const char *path, uint64_t *records, uint64_t *torn)
{
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) die("cannot open the WAL for recovery");
    Tree t;
    tree_init(&t);
    unsigned char buf[PAGE + RECORD];
    size_t have = 0;
    *records = 0;
    for (;;) {
        ssize_t r = read(fd, buf + have, PAGE);
        if (r < 0 && errno == EINTR) continue;
        if (r < 0) die("WAL read failed");
        if (r == 0) break;
        have += (size_t)r;
        size_t at = 0;
        while (have - at >= RECORD) {
            const unsigned char *p = buf + at;
            uint32_t op = get32(p + 4), seq = get32(p + 24);
            uint64_t k = get64(p + 8), v = get64(p + 16);
            if (get32(p) != WAL_MAGIC || seq != (uint32_t)*records || get32(p + 28) != record_check(op, k, v, seq))
                die("corrupt WAL record");
            if (op == OP_PUT)
                tree_put(&t, k, v);
            else if (op == OP_DEL)
                tree_del(&t, k);
            else
                die("unknown WAL operation");
            (*records)++;
            at += RECORD;
        }
        memmove(buf, buf + at, have - at);
        have -= at;
    }
    if (close(fd) != 0) die("close failed");
    *torn = have;
    Shape s = tree_shape(&t);
    tree_free(&t);
    return s;
}

static void wal_round(uint64_t n, const char *dir, uint64_t group, int latency, uint64_t *lat, uint64_t *sync_lat)
{
    char path[4096];
    if (snprintf(path, sizeof path, "%s/btree.wal", dir) >= (int)sizeof path) die("directory path too long");
    Wal w = {0};
    w.group = group;
    w.sync_lat = sync_lat;
    w.fd = open(path, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0600);
    if (w.fd < 0) die("cannot create the WAL");
    Tree t;
    tree_init(&t);
    uint64_t ns[2], tick = 0, m = 0;

    uint64_t t0 = now_ns();
    for (uint64_t i = 0; i < n; i++, m++) {
        if (latency) tick = now_ns();
        uint64_t k = key_of(i);
        wal_append(&w, OP_PUT, k, val_of(k), latency);
        tree_put(&t, k, val_of(k));
        if (latency) lat[m] = now_ns() - tick;
    }
    for (uint64_t j = 0; j < n; j += 2, m++) {
        if (latency) tick = now_ns();
        wal_append(&w, OP_DEL, key_of(j), 0, latency);
        tree_del(&t, key_of(j));
        if (latency) lat[m] = now_ns() - tick;
    }
    if (group && w.records % group != 0)
        wal_sync(&w, latency);
    else
        wal_flush(&w);
    ns[0] = now_ns() - t0;
    Shape live = tree_shape(&t);
    tree_free(&t);

    /* The crash: the first TORN bytes of the next record reach the file. */
    unsigned char tail[RECORD];
    encode(tail, OP_PUT, key_of(n), val_of(key_of(n)), (uint32_t)w.records);
    write_all(w.fd, tail, TORN);
    if (close(w.fd) != 0) die("close failed");

    uint64_t records, torn;
    t0 = now_ns();
    Shape recovered = recover(path, &records, &torn);
    ns[1] = now_ns() - t0;

    printf("{\"ns\":{\"wal_write\":%llu,\"recovery\":%llu},\"check\":{\"written\":{\"records\":%llu,\"bytes\":%llu,"
           "\"fsyncs\":%llu},",
           (unsigned long long)ns[0], (unsigned long long)ns[1], (unsigned long long)w.records,
           (unsigned long long)(w.bytes + TORN), (unsigned long long)w.fsyncs);
    print_shape("live", live);
    printf(",\"recovered\":{\"records\":%llu,\"torn_bytes\":%llu},", (unsigned long long)records,
           (unsigned long long)torn);
    print_shape("recovered_tree", recovered);
    printf("}");
    if (latency) {
        printf(",\"latency\":{");
        print_latency("wal_write", lat, m);
        if (group) {
            printf(",");
            print_latency("fsync", sync_lat, w.fsyncs);
        }
        printf("}");
    }
    printf("}");
}

static uint64_t parse_u64(const char *s)
{
    if (!*s) die("bad number");
    uint64_t v = 0;
    for (; *s; s++) {
        if (*s < '0' || *s > '9' || v > (UINT64_MAX - 9) / 10) die("bad number");
        v = v * 10 + (uint64_t)(*s - '0');
    }
    return v;
}

int main(int argc, char **argv)
{
    int wal = argc == 6 && strcmp(argv[1], "wal") == 0;
    if (!wal && !(argc == 4 && strcmp(argv[1], "memory") == 0))
        die("usage: btree memory N ROUNDS | btree wal N ROUNDS DIR GROUP");
    uint64_t n = parse_u64(argv[2]), rounds = parse_u64(argv[3]);
    uint64_t group = wal ? parse_u64(argv[5]) : 0;
    if (n < SCAN_LEN || n > 10000000 || rounds < 1) die("need 100 <= N <= 10000000 and ROUNDS >= 1");
    uint64_t mutations = n + (n + 1) / 2;
    uint64_t *lat[4];
    for (int i = 0; i < 4; i++) {
        lat[i] = malloc((size_t)(mutations + 1) * sizeof(uint64_t));
        if (!lat[i]) die("out of memory");
    }
    printf("{\"mode\":\"%s\",\"n\":%llu,\"group\":%llu,\"rounds\":[", wal ? "wal" : "memory", (unsigned long long)n,
           (unsigned long long)group);
    /* ROUNDS throughput rounds, then one round that times every operation. */
    for (uint64_t r = 0; r <= rounds; r++) {
        if (r == rounds) printf("],\"latency_round\":");
        else if (r) printf(",");
        if (wal)
            wal_round(n, argv[4], group, r == rounds, lat[0], lat[1]);
        else
            memory_round(n, r == rounds, lat);
    }
    printf("}\n");
    for (int i = 0; i < 4; i++) free(lat[i]);
    if (fflush(stdout) != 0) die("stdout write failed");
    return 0;
}
