// C++ port of the B+ tree key-value and WAL benchmark (see btree.c, the
// reference, and README.md).
//
//   btree memory N ROUNDS
//   btree wal N ROUNDS DIR GROUP
//
// A line-by-line port of btree.c: the same node layout, split, borrow and
// merge rules give the same tree shape. Nodes come from new and delete; the
// WAL uses POSIX open/write/read/fdatasync because streams cannot fdatasync.
#include <fcntl.h>
#include <unistd.h>

#include <algorithm>
#include <cerrno>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <new>
#include <string>
#include <vector>

namespace {

constexpr int MAX_KEYS = 63;
constexpr int MIN_KEYS = 31;
constexpr std::uint64_t SCAN_LEN = 100;
constexpr std::size_t PAGE = 4096;
constexpr std::size_t RECORD = 32;
constexpr std::size_t TORN = 20;
constexpr std::uint32_t WAL_MAGIC = 0x57414C31u;
constexpr std::uint32_t OP_PUT = 1u;
constexpr std::uint32_t OP_DEL = 2u;
constexpr std::uint32_t FNV_INIT = 2166136261u;

struct Node {
    bool leaf = false;
    int n = 0;
    std::uint64_t keys[MAX_KEYS] = {};
    std::uint64_t vals[MAX_KEYS] = {};
    Node *kids[MAX_KEYS + 1] = {};
    Node *next = nullptr;
};

[[noreturn]] void die(const char *what)
{
    std::fprintf(stderr, "btree: %s\n", what);
    std::exit(1);
}

std::uint64_t now_ns()
{
    auto d = std::chrono::steady_clock::now().time_since_epoch();
    return static_cast<std::uint64_t>(std::chrono::duration_cast<std::chrono::nanoseconds>(d).count());
}

std::uint64_t key_of(std::uint64_t i) { return (i * 2654435761u) & 0xffffffffu; }
std::uint64_t val_of(std::uint64_t k) { return k ^ 0x5bd1e995u; }
std::uint32_t fnv(std::uint32_t h, std::uint64_t x)
{
    return static_cast<std::uint32_t>((h ^ static_cast<std::uint32_t>(x)) * 16777619u);
}

Node *node_new(bool leaf)
{
    Node *n = new (std::nothrow) Node();
    if (!n) die("out of memory");
    n->leaf = leaf;
    return n;
}

void node_free_all(Node *n)
{
    if (!n->leaf)
        for (int i = 0; i <= n->n; i++) node_free_all(n->kids[i]);
    delete n;
}

// First index i with k < keys[i], or n.
int child_index(const Node *n, std::uint64_t k)
{
    int i = 0;
    while (i < n->n && k >= n->keys[i]) i++;
    return i;
}

// First index i with keys[i] >= k, or n.
int lower_bound(const Node *n, std::uint64_t k)
{
    int i = 0;
    while (i < n->n && n->keys[i] < k) i++;
    return i;
}

void split_child(Node *parent, int i)
{
    Node *c = parent->kids[i];
    Node *r = node_new(c->leaf);
    std::uint64_t sep;
    if (c->leaf) {
        // left keeps 32, right takes 31; the separator is copied up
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
        // left keeps 31 keys, key 31 moves up, right takes 31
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

void borrow_left(Node *parent, int i)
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

void borrow_right(Node *parent, int i)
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

// Merges kids[i + 1] into kids[i] and deletes it.
void merge(Node *parent, int i)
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
    delete r;
}

// Gives kids[i] (which has MIN_KEYS) one more key; returns the index of the
// child that now covers the range kids[i] covered.
int fill(Node *parent, int i)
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

struct Shape {
    std::uint64_t height, nodes, leaves, count;
    std::uint32_t fnv;
};

void shape_walk(const Node *n, std::uint64_t depth, Shape &s)
{
    s.nodes++;
    if (n->leaf) {
        s.leaves++;
        if (depth > s.height) s.height = depth;
        return;
    }
    for (int i = 0; i <= n->n; i++) shape_walk(n->kids[i], depth + 1, s);
}

class Tree {
public:
    Tree() : root_(node_new(true)) {}
    ~Tree() { node_free_all(root_); }
    Tree(const Tree &) = delete;
    Tree &operator=(const Tree &) = delete;

    // Inserts or replaces; returns true when the key was new.
    bool put(std::uint64_t k, std::uint64_t v)
    {
        if (root_->n == MAX_KEYS) {
            Node *r = node_new(false);
            r->kids[0] = root_;
            root_ = r;
            split_child(r, 0);
        }
        Node *n = root_;
        for (;;) {
            if (n->leaf) {
                int pos = lower_bound(n, k);
                if (pos < n->n && n->keys[pos] == k) {
                    n->vals[pos] = v;
                    return false;
                }
                for (int j = n->n; j > pos; j--) {
                    n->keys[j] = n->keys[j - 1];
                    n->vals[j] = n->vals[j - 1];
                }
                n->keys[pos] = k;
                n->vals[pos] = v;
                n->n++;
                return true;
            }
            int i = child_index(n, k);
            if (n->kids[i]->n == MAX_KEYS) {
                split_child(n, i);
                if (k >= n->keys[i]) i++;
            }
            n = n->kids[i];
        }
    }

    bool get(std::uint64_t k, std::uint64_t &v) const
    {
        const Node *n = root_;
        while (!n->leaf) n = n->kids[child_index(n, k)];
        int pos = lower_bound(n, k);
        if (pos < n->n && n->keys[pos] == k) {
            v = n->vals[pos];
            return true;
        }
        return false;
    }

    // Removes a key; returns true when it was present.
    bool del(std::uint64_t k)
    {
        Node *n = root_;
        bool found = false;
        for (;;) {
            if (n->leaf) {
                int pos = lower_bound(n, k);
                if (pos < n->n && n->keys[pos] == k) {
                    for (int j = pos; j < n->n - 1; j++) {
                        n->keys[j] = n->keys[j + 1];
                        n->vals[j] = n->vals[j + 1];
                    }
                    n->n--;
                    found = true;
                }
                break;
            }
            int i = child_index(n, k);
            if (n->kids[i]->n == MIN_KEYS) i = fill(n, i);
            n = n->kids[i];
        }
        if (!root_->leaf && root_->n == 0) {
            Node *old = root_;
            root_ = old->kids[0];
            delete old;
        }
        return found;
    }

    // Folds up to `limit` entries with key >= start into h; returns the count.
    std::uint64_t scan(std::uint64_t start, std::uint64_t limit, std::uint32_t &h) const
    {
        const Node *n = root_;
        while (!n->leaf) n = n->kids[child_index(n, start)];
        int pos = lower_bound(n, start);
        std::uint64_t seen = 0;
        while (n && seen < limit) {
            if (pos == n->n) {
                n = n->next;
                pos = 0;
                continue;
            }
            h = fnv(fnv(h, n->keys[pos]), n->vals[pos]);
            pos++;
            seen++;
        }
        return seen;
    }

    // Height, node and leaf counts, and the full-scan digest.
    Shape shape() const
    {
        Shape s = {0, 0, 0, 0, FNV_INIT};
        shape_walk(root_, 1, s);
        const Node *n = root_;
        while (!n->leaf) n = n->kids[0];
        for (; n; n = n->next)
            for (int i = 0; i < n->n; i++) {
                s.fnv = fnv(fnv(s.fnv, n->keys[i]), n->vals[i]);
                s.count++;
            }
        return s;
    }

private:
    Node *root_;
};

// ---- output -----------------------------------------------------------------

using ull = unsigned long long;

void print_shape(const char *name, const Shape &s)
{
    std::printf("\"%s\":{\"height\":%llu,\"nodes\":%llu,\"leaves\":%llu,\"count\":%llu,\"fnv\":%u}", name,
                static_cast<ull>(s.height), static_cast<ull>(s.nodes), static_cast<ull>(s.leaves),
                static_cast<ull>(s.count), static_cast<unsigned>(s.fnv));
}

// Nearest-rank percentiles of n > 0 samples; sorts them.
void print_latency(const char *name, std::uint64_t *v, std::uint64_t n)
{
    std::sort(v, v + n);
    std::printf("\"%s\":{\"p50\":%llu,\"p95\":%llu,\"p99\":%llu,\"max\":%llu}", name,
                static_cast<ull>(v[(500 * n + 999) / 1000 - 1]), static_cast<ull>(v[(950 * n + 999) / 1000 - 1]),
                static_cast<ull>(v[(990 * n + 999) / 1000 - 1]), static_cast<ull>(v[n - 1]));
}

// ---- memory mode --------------------------------------------------------------

void memory_round(std::uint64_t n, bool latency, std::vector<std::uint64_t> *lat)
{
    Tree t;
    std::uint64_t ns[5], t0, tick = 0;
    std::uint64_t scans = n / SCAN_LEN;

    t0 = now_ns();
    for (std::uint64_t i = 0; i < n; i++) {
        if (latency) tick = now_ns();
        std::uint64_t k = key_of(i);
        if (!t.put(k, val_of(k))) die("duplicate insert");
        if (latency) lat[0][i] = now_ns() - tick;
    }
    ns[0] = now_ns() - t0;
    Shape inserted = t.shape();

    std::uint64_t hits = 0;
    std::uint32_t lookup_fnv = FNV_INIT;
    t0 = now_ns();
    for (std::uint64_t j = 0; j < n; j++) {
        if (latency) tick = now_ns();
        std::uint64_t k = j % 4 == 3 ? key_of(n + j) : key_of(j), v;
        if (t.get(k, v)) {
            hits++;
            lookup_fnv = fnv(lookup_fnv, v);
        }
        if (latency) lat[1][j] = now_ns() - tick;
    }
    ns[1] = now_ns() - t0;

    std::uint64_t entries = 0;
    std::uint32_t scan_fnv = FNV_INIT;
    t0 = now_ns();
    for (std::uint64_t j = 0; j < scans; j++) {
        if (latency) tick = now_ns();
        entries += t.scan(key_of(j * 7919 % n), SCAN_LEN, scan_fnv);
        if (latency) lat[2][j] = now_ns() - tick;
    }
    ns[2] = now_ns() - t0;

    std::uint32_t full_fnv = FNV_INIT;
    t0 = now_ns();
    std::uint64_t full = t.scan(0, std::numeric_limits<std::uint64_t>::max(), full_fnv);
    ns[3] = now_ns() - t0;

    std::uint64_t removed = 0;
    t0 = now_ns();
    for (std::uint64_t j = 0; j < n; j += 2) {
        if (latency) tick = now_ns();
        removed += t.del(key_of(j)) ? 1u : 0u;
        if (latency) lat[3][j / 2] = now_ns() - tick;
    }
    ns[4] = now_ns() - t0;
    Shape deleted = t.shape();

    std::printf("{\"ns\":{\"insert\":%llu,\"lookup\":%llu,\"scan\":%llu,\"full_scan\":%llu,\"delete\":%llu},\"check\":{",
                static_cast<ull>(ns[0]), static_cast<ull>(ns[1]), static_cast<ull>(ns[2]), static_cast<ull>(ns[3]),
                static_cast<ull>(ns[4]));
    print_shape("inserted", inserted);
    std::printf(",\"lookup\":{\"hits\":%llu,\"fnv\":%u},\"scan\":{\"scans\":%llu,\"entries\":%llu,\"fnv\":%u},"
                "\"full_scan\":{\"count\":%llu,\"fnv\":%u},\"delete\":{\"removed\":%llu},",
                static_cast<ull>(hits), static_cast<unsigned>(lookup_fnv), static_cast<ull>(scans),
                static_cast<ull>(entries), static_cast<unsigned>(scan_fnv), static_cast<ull>(full),
                static_cast<unsigned>(full_fnv), static_cast<ull>(removed));
    print_shape("deleted", deleted);
    std::printf("}");
    if (latency) {
        std::printf(",\"latency\":{");
        print_latency("insert", lat[0].data(), n);
        std::printf(",");
        print_latency("lookup", lat[1].data(), n);
        std::printf(",");
        print_latency("scan", lat[2].data(), scans);
        std::printf(",");
        print_latency("delete", lat[3].data(), (n + 1) / 2);
        std::printf("}");
    }
    std::printf("}");
}

// ---- WAL mode -----------------------------------------------------------------

void put32(unsigned char *p, std::uint32_t x)
{
    for (int i = 0; i < 4; i++) p[i] = static_cast<unsigned char>(x >> (8 * i));
}

void put64(unsigned char *p, std::uint64_t x)
{
    for (int i = 0; i < 8; i++) p[i] = static_cast<unsigned char>(x >> (8 * i));
}

std::uint32_t get32(const unsigned char *p)
{
    std::uint32_t x = 0;
    for (int i = 0; i < 4; i++) x |= static_cast<std::uint32_t>(p[i]) << (8 * i);
    return x;
}

std::uint64_t get64(const unsigned char *p)
{
    std::uint64_t x = 0;
    for (int i = 0; i < 8; i++) x |= static_cast<std::uint64_t>(p[i]) << (8 * i);
    return x;
}

std::uint32_t record_check(std::uint32_t op, std::uint64_t k, std::uint64_t v, std::uint32_t seq)
{
    std::uint32_t h = FNV_INIT;
    h = fnv(h, WAL_MAGIC);
    h = fnv(h, op);
    h = fnv(h, k & 0xffffffffu);
    h = fnv(h, k >> 32);
    h = fnv(h, v & 0xffffffffu);
    h = fnv(h, v >> 32);
    return fnv(h, seq);
}

void encode(unsigned char *p, std::uint32_t op, std::uint64_t k, std::uint64_t v, std::uint32_t seq)
{
    put32(p, WAL_MAGIC);
    put32(p + 4, op);
    put64(p + 8, k);
    put64(p + 16, v);
    put32(p + 24, seq);
    put32(p + 28, record_check(op, k, v, seq));
}

void write_all(int fd, const unsigned char *p, std::size_t len)
{
    while (len > 0) {
        ssize_t w = ::write(fd, p, len);
        if (w < 0 && errno == EINTR) continue;
        if (w <= 0) die("WAL write failed");
        p += w;
        len -= static_cast<std::size_t>(w);
    }
}

struct Wal {
    int fd = -1;
    std::uint64_t group = 0;
    unsigned char page[PAGE] = {};
    std::size_t used = 0;
    std::uint64_t records = 0, bytes = 0, fsyncs = 0;
    std::uint64_t *sync_lat = nullptr;

    void flush()
    {
        write_all(fd, page, used);
        bytes += used;
        used = 0;
    }

    void sync(bool latency)
    {
        std::uint64_t tick = latency ? now_ns() : 0;
        flush();
        if (::fdatasync(fd) != 0) die("fdatasync failed");
        if (latency) sync_lat[fsyncs] = now_ns() - tick;
        fsyncs++;
    }

    void append(std::uint32_t op, std::uint64_t k, std::uint64_t v, bool latency)
    {
        encode(page + used, op, k, v, static_cast<std::uint32_t>(records));
        used += RECORD;
        records++;
        if (used == PAGE) flush();
        if (group && records % group == 0) sync(latency);
    }
};

Shape recover(const char *path, std::uint64_t &records, std::uint64_t &torn)
{
    int fd = ::open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) die("cannot open the WAL for recovery");
    Tree t;
    unsigned char buf[PAGE + RECORD];
    std::size_t have = 0;
    records = 0;
    for (;;) {
        ssize_t r = ::read(fd, buf + have, PAGE);
        if (r < 0 && errno == EINTR) continue;
        if (r < 0) die("WAL read failed");
        if (r == 0) break;
        have += static_cast<std::size_t>(r);
        std::size_t at = 0;
        while (have - at >= RECORD) {
            const unsigned char *p = buf + at;
            std::uint32_t op = get32(p + 4), seq = get32(p + 24);
            std::uint64_t k = get64(p + 8), v = get64(p + 16);
            if (get32(p) != WAL_MAGIC || seq != static_cast<std::uint32_t>(records) ||
                get32(p + 28) != record_check(op, k, v, seq))
                die("corrupt WAL record");
            if (op == OP_PUT)
                t.put(k, v);
            else if (op == OP_DEL)
                t.del(k);
            else
                die("unknown WAL operation");
            records++;
            at += RECORD;
        }
        std::memmove(buf, buf + at, have - at);
        have -= at;
    }
    if (::close(fd) != 0) die("close failed");
    torn = have;
    return t.shape();
}

void wal_round(std::uint64_t n, const char *dir, std::uint64_t group, bool latency, std::uint64_t *lat,
               std::uint64_t *sync_lat)
{
    std::string path = std::string(dir) + "/btree.wal";
    if (path.size() >= 4096) die("directory path too long");
    Wal w;
    w.group = group;
    w.sync_lat = sync_lat;
    w.fd = ::open(path.c_str(), O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0600);
    if (w.fd < 0) die("cannot create the WAL");
    std::uint64_t ns[2], tick = 0, m = 0;
    Shape live;
    {
        Tree t;
        std::uint64_t t0 = now_ns();
        for (std::uint64_t i = 0; i < n; i++, m++) {
            if (latency) tick = now_ns();
            std::uint64_t k = key_of(i);
            w.append(OP_PUT, k, val_of(k), latency);
            t.put(k, val_of(k));
            if (latency) lat[m] = now_ns() - tick;
        }
        for (std::uint64_t j = 0; j < n; j += 2, m++) {
            if (latency) tick = now_ns();
            w.append(OP_DEL, key_of(j), 0, latency);
            t.del(key_of(j));
            if (latency) lat[m] = now_ns() - tick;
        }
        if (group && w.records % group != 0)
            w.sync(latency);
        else
            w.flush();
        ns[0] = now_ns() - t0;
        live = t.shape();
    }

    // The crash: the first TORN bytes of the next record reach the file.
    unsigned char tail[RECORD];
    encode(tail, OP_PUT, key_of(n), val_of(key_of(n)), static_cast<std::uint32_t>(w.records));
    write_all(w.fd, tail, TORN);
    if (::close(w.fd) != 0) die("close failed");

    std::uint64_t records, torn;
    std::uint64_t t0 = now_ns();
    Shape recovered = recover(path.c_str(), records, torn);
    ns[1] = now_ns() - t0;

    std::printf("{\"ns\":{\"wal_write\":%llu,\"recovery\":%llu},\"check\":{\"written\":{\"records\":%llu,\"bytes\":%llu,"
                "\"fsyncs\":%llu},",
                static_cast<ull>(ns[0]), static_cast<ull>(ns[1]), static_cast<ull>(w.records),
                static_cast<ull>(w.bytes + TORN), static_cast<ull>(w.fsyncs));
    print_shape("live", live);
    std::printf(",\"recovered\":{\"records\":%llu,\"torn_bytes\":%llu},", static_cast<ull>(records),
                static_cast<ull>(torn));
    print_shape("recovered_tree", recovered);
    std::printf("}");
    if (latency) {
        std::printf(",\"latency\":{");
        print_latency("wal_write", lat, m);
        if (group) {
            std::printf(",");
            print_latency("fsync", sync_lat, w.fsyncs);
        }
        std::printf("}");
    }
    std::printf("}");
}

std::uint64_t parse_u64(const char *s)
{
    if (!*s) die("bad number");
    std::uint64_t v = 0;
    for (; *s; s++) {
        if (*s < '0' || *s > '9' || v > (std::numeric_limits<std::uint64_t>::max() - 9) / 10) die("bad number");
        v = v * 10 + static_cast<std::uint64_t>(*s - '0');
    }
    return v;
}

} // namespace

int main(int argc, char **argv)
{
    bool wal = argc == 6 && std::strcmp(argv[1], "wal") == 0;
    if (!wal && !(argc == 4 && std::strcmp(argv[1], "memory") == 0))
        die("usage: btree memory N ROUNDS | btree wal N ROUNDS DIR GROUP");
    std::uint64_t n = parse_u64(argv[2]), rounds = parse_u64(argv[3]);
    std::uint64_t group = wal ? parse_u64(argv[5]) : 0;
    if (n < SCAN_LEN || n > 10000000 || rounds < 1) die("need 100 <= N <= 10000000 and ROUNDS >= 1");
    std::uint64_t mutations = n + (n + 1) / 2;
    std::vector<std::uint64_t> lat[4];
    try {
        for (auto &l : lat) l.assign(static_cast<std::size_t>(mutations + 1), 0);
    } catch (const std::bad_alloc &) {
        die("out of memory");
    }
    std::printf("{\"mode\":\"%s\",\"n\":%llu,\"group\":%llu,\"rounds\":[", wal ? "wal" : "memory", static_cast<ull>(n),
                static_cast<ull>(group));
    // ROUNDS throughput rounds, then one round that times every operation.
    for (std::uint64_t r = 0; r <= rounds; r++) {
        if (r == rounds)
            std::printf("],\"latency_round\":");
        else if (r)
            std::printf(",");
        if (wal)
            wal_round(n, argv[4], group, r == rounds, lat[0].data(), lat[1].data());
        else
            memory_round(n, r == rounds, lat);
    }
    std::printf("}\n");
    if (std::fflush(stdout) != 0) die("stdout write failed");
    return 0;
}
