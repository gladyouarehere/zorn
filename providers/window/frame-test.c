/* Unit checks of the shared frame transport rules in frame.h. */
#define _GNU_SOURCE
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <fcntl.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>

#define ZORN_WINDOW_RECEIVER

#include "frame.h"

static int failures;
#define CHECK(cond)                                                              \
    do {                                                                         \
        if (!(cond)) {                                                           \
            fprintf(stderr, "frame-test:%d: check failed: %s\n", __LINE__, #cond); \
            failures++;                                                          \
        }                                                                        \
    } while (0)

/* The present-group geometry vectors of tests/conformance/frame-size-contract. */
static void geometry(void)
{
    static const struct { uint32_t w, h; int result; uint64_t stride, length; } cases[] = {
        {128, 128, 0, 512, 65536},
        {129, 128, 0, 516, 66048},
        {320, 200, 0, 1280, 256000},
        {3840, 2160, 0, 15360, 33177600},
        {7680, 4320, 0, 30720, 132710400},
        {8193, 200, 0, 32772, 6554400},
        {16777216, 1, 0, 67108864, 67108864},
        {1073741823, 1, 0, 4294967292, 4294967292},
        {1073741824, 1, -EMSGSIZE, 0, 0},
        {4294967295u, 4294967295u, -EOVERFLOW, 0, 0},
        {0, 1, -EINVAL, 0, 0},
        {1, 0, -EINVAL, 0, 0},
        {0, 0, -EINVAL, 0, 0},
    };
    for (size_t i = 0; i < sizeof cases / sizeof cases[0]; i++) {
        int64_t r = zorn_window_geometry(cases[i].w, cases[i].h);
        if (cases[i].result) CHECK(r == cases[i].result);
        else CHECK(r == (int64_t)cases[i].length && cases[i].stride == (uint64_t)cases[i].w * 4u);
    }
}

static void budgets(void)
{
    CHECK(zorn_window_parse_budget(NULL, 7) == 7);
    CHECK(zorn_window_parse_budget("", 7) == 7);
    CHECK(zorn_window_parse_budget("0", 7) == 7);
    CHECK(zorn_window_parse_budget("12x", 7) == 7);
    CHECK(zorn_window_parse_budget("-1", 7) == 7);
    CHECK(zorn_window_parse_budget("99999999999999999999999", 7) == 7);
    CHECK(zorn_window_parse_budget("50331648", 7) == 50331648);
    CHECK(zorn_window_capacity(1) == ZORN_WINDOW_ALIGN);
    CHECK(zorn_window_capacity(ZORN_WINDOW_ALIGN) == ZORN_WINDOW_ALIGN);
    CHECK(zorn_window_capacity(ZORN_WINDOW_ALIGN + 1) == 2 * ZORN_WINDOW_ALIGN);
    CHECK(zorn_window_capacity(0) == 0);
    CHECK(zorn_window_capacity(ZORN_WINDOW_BUDGET_MAX + 1) == 0);
}

/* Budget vectors: an 8K frame over budget, a second 4K frame while one is
 * queued, a retry after release, and exhausted slots with bytes left. */
static void budget_vectors(void)
{
    zorn_window_slot_t slots[ZORN_WINDOW_SLOTS] = {{0}};
    const uint64_t k4 = zorn_window_round(33177600), k8 = zorn_window_round(132710400);
    CHECK(zorn_window_reserve(slots, zorn_window_capacity(67108864), 0, 0, k8) == -ENOSPC);
    const uint64_t cap = zorn_window_capacity(50331648);
    CHECK(zorn_window_reserve(slots, cap, 0, 0, k4) == 0);
    slots[1] = (zorn_window_slot_t){0, k4};
    CHECK(zorn_window_reserve(slots, cap, 1, 0, k4) == -EAGAIN);
    CHECK(zorn_window_reserve(slots, cap, 1, 1, k4) == 0);
    const uint64_t small = zorn_window_round(65536), big = zorn_window_capacity(UINT64_C(1) << 30);
    for (uint64_t s = 1; s <= ZORN_WINDOW_SLOTS; s++)
        slots[s % ZORN_WINDOW_SLOTS] = (zorn_window_slot_t){(s - 1) * small, small};
    CHECK(zorn_window_reserve(slots, big, ZORN_WINDOW_SLOTS, 0, small) == -EAGAIN);
    CHECK(zorn_window_reserve(slots, big, ZORN_WINDOW_SLOTS, 1, small) == 0);
    /* Inconsistent shared records are a protocol failure, not a reservation. */
    CHECK(zorn_window_reserve(slots, big, 3, 4, small) == -EPROTO);
    CHECK(zorn_window_reserve(slots, big, ZORN_WINDOW_SLOTS + 2, 1, small) == -EPROTO);
    slots[2] = (zorn_window_slot_t){big, small};
    CHECK(zorn_window_reserve(slots, big, 2, 1, small) == -EPROTO);
}

static uint64_t next_random(uint64_t *state)
{
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    return *state;
}

/* Random producer/consumer runs: a reservation never overlaps a queued frame,
 * an empty queue always admits any frame up to the capacity at offset 0, and
 * frames that keep up stay at the start of the arena. */
static void ring_model(void)
{
    uint64_t rng = UINT64_C(0x9e3779b97f4a7c15);
    for (int run = 0; run < 200; run++) {
        const uint64_t cap = ZORN_WINDOW_ALIGN * (1 + next_random(&rng) % 64);
        zorn_window_slot_t slots[ZORN_WINDOW_SLOTS] = {{0}};
        uint64_t seq = 0, done = 0, high = 0;
        for (int step = 0; step < 4000; step++) {
            if (next_random(&rng) % 3 == 0 && done < seq) {
                done++;
                continue;
            }
            const uint64_t size = ZORN_WINDOW_ALIGN * (1 + next_random(&rng) % (cap / ZORN_WINDOW_ALIGN));
            const int64_t r = zorn_window_reserve(slots, cap, seq, done, size);
            if (seq == done) CHECK(r == 0);
            if (r == -EAGAIN) continue;
            CHECK(r >= 0);
            if (r < 0) break;
            const uint64_t offset = (uint64_t)r;
            CHECK(offset % ZORN_WINDOW_ALIGN == 0 && offset + size <= cap);
            for (uint64_t q = done + 1; q <= seq; q++) {
                const zorn_window_slot_t s = slots[q % ZORN_WINDOW_SLOTS];
                CHECK(offset + size <= s.offset || s.offset + s.size <= offset);
            }
            seq++;
            slots[seq % ZORN_WINDOW_SLOTS] = (zorn_window_slot_t){offset, size};
            if (offset + size > high) high = offset + size;
        }
        CHECK(high <= cap);
    }
    /* A consumer that keeps up with equal frames reuses the same space. */
    zorn_window_slot_t slots[ZORN_WINDOW_SLOTS] = {{0}};
    const uint64_t cap = 64 * ZORN_WINDOW_ALIGN, size = 4 * ZORN_WINDOW_ALIGN;
    uint64_t high = 0;
    for (uint64_t seq = 0; seq < 1000; seq++) {
        uint64_t done = seq > 0 ? seq - 1 : 0; /* one frame behind */
        const int64_t r = zorn_window_reserve(slots, cap, seq, done, size);
        CHECK(r >= 0);
        const uint64_t offset = r < 0 ? 0 : (uint64_t)r;
        slots[(seq + 1) % ZORN_WINDOW_SLOTS] = (zorn_window_slot_t){offset, size};
        if (offset + size > high) high = offset + size;
    }
    CHECK(high <= 2 * size);
}

static void frame_checks(void)
{
    const uint64_t cap = zorn_window_capacity(UINT64_C(256) << 20);
    zorn_window_frame_msg_t ok = {ZORN_WINDOW_FRAME, 3840, 2160, 15360, 1, 0, 33177600};
    CHECK(zorn_window_check_frame(&ok, cap, 0) == 0);
    zorn_window_frame_msg_t m = ok;
    m.seq = 2;
    CHECK(zorn_window_check_frame(&m, cap, 0) == -EPROTO); /* skipped frame */
    m = ok;
    m.seq = 1;
    CHECK(zorn_window_check_frame(&m, cap, 1) == -EPROTO); /* replayed frame */
    m = ok;
    m.type = ZORN_WINDOW_OPEN;
    CHECK(zorn_window_check_frame(&m, cap, 0) == -EPROTO);
    m = ok;
    m.stride = 15364;
    CHECK(zorn_window_check_frame(&m, cap, 0) == -EPROTO);
    m = ok;
    m.length = 33177604;
    CHECK(zorn_window_check_frame(&m, cap, 0) == -EPROTO);
    m = ok;
    m.width = 0;
    m.stride = 0;
    m.length = 0;
    CHECK(zorn_window_check_frame(&m, cap, 0) == -EPROTO);
    m = ok;
    m.offset = 4096;
    CHECK(zorn_window_check_frame(&m, cap, 0) == -EPROTO); /* unaligned */
    m = ok;
    m.offset = cap - ZORN_WINDOW_ALIGN;
    CHECK(zorn_window_check_frame(&m, cap, 0) == -EPROTO); /* runs past the ring */
    m = ok;
    m.offset = UINT64_MAX - ZORN_WINDOW_ALIGN + 1;
    CHECK(zorn_window_check_frame(&m, cap, 0) == -EPROTO);
    m = ok;
    m.width = 1073741824;
    m.height = 1;
    m.stride = 0;
    m.length = 0;
    CHECK(zorn_window_check_frame(&m, cap, 0) == -EPROTO); /* not one Bytes */
    zorn_window_frame_msg_t k8 = {ZORN_WINDOW_FRAME, 7680, 4320, 30720, 7, 0, 132710400};
    CHECK(zorn_window_check_frame(&k8, cap, 6) == 0);
    CHECK(zorn_window_check_frame(&k8, zorn_window_capacity(67108864), 6) == -EPROTO);
}

static void observed_open(void)
{
    int arena = memfd_create("frame-test", MFD_ALLOW_SEALING);
    CHECK(arena >= 0);
    if (arena < 0) return;
    const uint64_t capacity = ZORN_WINDOW_ALIGN;
    CHECK(ftruncate(arena, (off_t)(ZORN_WINDOW_ARENA_HEADER + capacity)) == 0);
    CHECK(fcntl(arena, F_ADD_SEALS, ZORN_WINDOW_ARENA_SEALS) == 0);
    zorn_window_arena_t *header = mmap(NULL, ZORN_WINDOW_ARENA_HEADER, PROT_READ | PROT_WRITE,
                                       MAP_SHARED, arena, 0);
    CHECK(header != MAP_FAILED);
    if (header == MAP_FAILED) { close(arena); return; }
    header->magic = ZORN_WINDOW_ARENA_MAGIC;
    header->protocol = ZORN_WINDOW_PROTOCOL;
    header->capacity = capacity;
    for (int test = 0; test < 3; ++test) {
        int transport[2], view[2];
        if (socketpair(AF_UNIX, SOCK_SEQPACKET, 0, transport) < 0) { CHECK(false); break; }
        if (socketpair(AF_UNIX, SOCK_SEQPACKET, 0, view) < 0) {
            CHECK(false); close(transport[0]); close(transport[1]); break;
        }
        zorn_window_open_msg_t request = {
            test == 2 ? ZORN_WINDOW_OPEN : ZORN_WINDOW_OBSERVED_OPEN, 1, 1, ZORN_WINDOW_PROTOCOL
        };
        int descriptors[] = {arena, view[0]};
        size_t bytes = (test == 1 ? 1u : 2u) * sizeof(int);
        _Alignas(struct cmsghdr) unsigned char control[CMSG_SPACE(sizeof descriptors)] = {0};
        struct iovec vec = {&request, sizeof request};
        struct msghdr msg = {.msg_iov = &vec, .msg_iovlen = 1,
                             .msg_control = control, .msg_controllen = CMSG_SPACE(bytes)};
        struct cmsghdr *c = CMSG_FIRSTHDR(&msg);
        c->cmsg_level = SOL_SOCKET;
        c->cmsg_type = SCM_RIGHTS;
        c->cmsg_len = CMSG_LEN(bytes);
        memcpy(CMSG_DATA(c), descriptors, bytes);
        CHECK(sendmsg(transport[0], &msg, 0) == (ssize_t)sizeof request);
        zorn_window_rx_t rx = {0};
        int result = zorn_window_rx_open(transport[1], capacity, &rx);
        CHECK(result == (test == 0 ? 0 : EPROTO));
        if (!result) {
            CHECK(rx.view_fd >= 0);
            close(view[0]);
            view[0] = -1;
            zorn_window_rx_close(&rx);
            char byte;
            CHECK(recv(view[1], &byte, 1, MSG_DONTWAIT) == 0);
        }
        if (view[0] >= 0) close(view[0]);
        close(view[1]);
        close(transport[0]);
        close(transport[1]);
    }
    munmap(header, ZORN_WINDOW_ARENA_HEADER);
    close(arena);
}

int main(void)
{
    geometry();
    budgets();
    budget_vectors();
    ring_model();
    frame_checks();
    observed_open();
    if (failures) return 1;
    puts("PASS frame-test: geometry, budgets, ring reservation and descriptor checks");
    return 0;
}
