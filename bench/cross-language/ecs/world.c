#define _XOPEN_SOURCE 700
#include <inttypes.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

enum { WIDTH = 256, LANES = 4 * WIDTH };
typedef struct { uint32_t index, generation; } Handle;
typedef struct { uint32_t id, x, y, velocity; } Entity;
typedef struct {
    Entity *slots;
    uint32_t *generations;
    uint32_t high, free_head;
} Arena;
typedef struct { Handle current, retired; } Lane;
typedef struct {
    Arena arena;
    Lane lanes[LANES];
    uint32_t size, tick;
    uint64_t accepted, rejected;
} World;

static Entity spawn(uint32_t id)
{
    return (Entity){id, id * 3, id * 5, 1 + id % 31};
}

static bool live(const Arena *a, Handle h)
{
    return h.index < a->high && (h.generation & 1) && a->generations[h.index] == h.generation;
}

static Entity *at(Arena *a, Handle h)
{
    if (!live(a, h)) abort();
    return &a->slots[h.index];
}

static bool release(Arena *a, Handle h)
{
    if (!live(a, h)) return false;
    if (++a->generations[h.index] != UINT32_MAX - 1) {
        a->slots[h.index].id = a->free_head;
        a->free_head = h.index;
    }
    return true;
}

static Handle allocate(Arena *a, Entity entity)
{
    uint32_t i = a->free_head;
    if (i == UINT32_MAX)
        i = a->high++;
    else
        a->free_head = a->slots[i].id;
    a->slots[i] = entity;
    return (Handle){i, ++a->generations[i]};
}

static void step(World *w)
{
    Arena *a = &w->arena;
    uint32_t bucket = w->tick % 4 * WIDTH;
    if (w->tick) {
        uint32_t previous = (bucket + 3 * WIDTH) % LANES;
        for (uint32_t i = previous; i < previous + WIDTH; ++i) {
            at(a, w->lanes[i].current)->velocity += 7;
            ++w->accepted;
        }
    }
    for (uint32_t i = bucket; i < bucket + WIDTH; ++i) {
        Handle stale = w->lanes[i].retired;
        if (stale.generation) {
            if (release(a, stale)) abort();
            ++w->rejected;
        }
    }
    for (uint32_t i = bucket; i < bucket + WIDTH; ++i) {
        Handle h = w->lanes[i].current;
        if (!release(a, h)) abort();
        w->lanes[i].retired = h;
    }
    for (uint32_t i = 0; i < WIDTH; ++i)
        w->lanes[bucket + i].current = allocate(a, spawn(w->size + w->tick * WIDTH + i));

    for (uint32_t i = 0; i < a->high; ++i) {
        uint32_t generation = a->generations[i];
        if (generation & 1) {
            Entity *e = at(a, (Handle){i, generation});
            e->x += e->velocity;
            e->y += e->x;
        }
    }
    ++w->tick;
}

static uint64_t mix(uint64_t hash, uint64_t value)
{
    return (hash ^ value) * UINT64_C(1099511628211);
}

static uint64_t checksum(World *w)
{
    uint64_t hash = mix(UINT64_C(14695981039346656037), w->tick);
    hash = mix(mix(hash, w->accepted), w->rejected);
    uint32_t count = 0;
    for (uint32_t i = 0; i < w->arena.high; ++i) {
        uint32_t generation = w->arena.generations[i];
        if (generation & 1) {
            const Entity *e = at(&w->arena, (Handle){i, generation});
            hash = mix(mix(mix(mix(hash, e->id), e->x), e->y), e->velocity);
            ++count;
        }
    }
    if (count != w->size) abort();
    for (uint32_t i = 0; i < LANES; ++i)
        hash = mix(hash, at(&w->arena, w->lanes[i].current)->id);
    return hash;
}

static uint64_t now_ns(void)
{
    struct timespec time;
    if (clock_gettime(CLOCK_MONOTONIC, &time)) abort();
    return (uint64_t)time.tv_sec * UINT64_C(1000000000) + (uint64_t)time.tv_nsec;
}

int main(int argc, char **argv)
{
    if (argc != 4) return 2;
    uint32_t size = (uint32_t)strtoul(argv[1], NULL, 10);
    uint32_t warmup = (uint32_t)strtoul(argv[2], NULL, 10);
    uint32_t ticks = (uint32_t)strtoul(argv[3], NULL, 10);
    World world = {.size = size, .arena = {.free_head = UINT32_MAX}};
    world.arena.slots = calloc(size, sizeof *world.arena.slots);
    world.arena.generations = calloc(size, sizeof *world.arena.generations);
    uint64_t *frames = calloc(ticks, sizeof *frames);
    if (!world.arena.slots || !world.arena.generations || !frames) return 1;
    uint32_t stride = size / LANES;
    for (uint32_t i = 0; i < size; ++i) {
        Handle h = allocate(&world.arena, spawn(i));
        if (i < stride * LANES && i % stride == 0) world.lanes[i / stride].current = h;
    }
    for (uint32_t i = 0; i < warmup; ++i) step(&world);
    for (uint32_t i = 0; i < ticks; ++i) {
        uint64_t start = now_ns();
        step(&world);
        frames[i] = now_ns() - start;
    }
    printf("%016" PRIx64 "\n", checksum(&world));
    for (uint32_t i = 0; i < ticks; ++i) printf("%" PRIu64 "\n", frames[i]);
    free(world.arena.slots);
    free(world.arena.generations);
    free(frames);
    return 0;
}
