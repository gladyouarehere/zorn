#include <array>
#include <chrono>
#include <cinttypes>
#include <cstdio>
#include <cstdlib>
#include <vector>

constexpr uint32_t width = 256, lanes = width * 4;
struct Handle { uint32_t index, generation; };
struct Entity { uint32_t id, x, y, velocity; };
struct Lane { Handle current{}, retired{}; };

Entity spawn(uint32_t id) {
    return {id, id * 3, id * 5, 1 + id % 31};
}

class Arena {
    std::vector<Entity> slots;
    std::vector<uint32_t> generations;
    uint32_t free_head = UINT32_MAX;
public:
    explicit Arena(uint32_t size) {
        slots.reserve(size);
        generations.reserve(size);
    }
    bool live(Handle h) const {
        return h.index < slots.size() && (h.generation & 1) && generations[h.index] == h.generation;
    }
    Entity &at(Handle h) {
        if (!live(h)) std::abort();
        return slots[h.index];
    }
    bool release(Handle h) {
        if (!live(h)) return false;
        if (++generations[h.index] != UINT32_MAX - 1) {
            slots[h.index].id = free_head;
            free_head = h.index;
        }
        return true;
    }
    Handle allocate(Entity e) {
        if (free_head == UINT32_MAX) {
            auto index = static_cast<uint32_t>(slots.size());
            slots.push_back(e);
            generations.push_back(1);
            return {index, 1};
        }
        uint32_t index = free_head;
        free_head = slots[index].id;
        slots[index] = e;
        return {index, ++generations[index]};
    }
    template<typename Visit>
    void sweep(Visit visit) {
        for (uint32_t i = 0; i < slots.size(); ++i)
            if (auto gen = generations[i]; gen & 1) visit(at({i, gen}));
    }
};

uint64_t mix(uint64_t hash, uint64_t value) {
    return (hash ^ value) * UINT64_C(1099511628211);
}

class World {
    Arena arena;
    std::array<Lane, lanes> events;
    uint32_t size, tick = 0;
    uint64_t accepted = 0, rejected = 0;
public:
    explicit World(uint32_t count) : arena(count), size(count) {
        uint32_t stride = size / lanes;
        for (uint32_t i = 0; i < size; ++i) {
            auto h = arena.allocate(spawn(i));
            if (i < stride * lanes && i % stride == 0) events[i / stride].current = h;
        }
    }
    void step() {
        uint32_t bucket = tick % 4 * width;
        if (tick) {
            uint32_t previous = (bucket + 3 * width) % lanes;
            for (uint32_t i = previous; i < previous + width; ++i) {
                arena.at(events[i].current).velocity += 7;
                ++accepted;
            }
        }
        for (uint32_t i = bucket; i < bucket + width; ++i) {
            const auto h = events[i].retired;
            if (h.generation) {
                if (arena.release(h)) std::abort();
                ++rejected;
            }
        }
        for (uint32_t i = bucket; i < bucket + width; ++i) {
            auto &event = events[i];
            if (!arena.release(event.current)) std::abort();
            event.retired = event.current;
        }
        for (uint32_t i = 0; i < width; ++i)
            events[bucket + i].current = arena.allocate(spawn(size + tick * width + i));
        arena.sweep([](Entity &e) {
            e.x += e.velocity;
            e.y += e.x;
        });
        ++tick;
    }
    uint64_t checksum() {
        uint64_t hash = mix(mix(mix(UINT64_C(14695981039346656037), tick), accepted), rejected);
        uint32_t live = 0;
        arena.sweep([&](const Entity &e) {
            hash = mix(mix(mix(mix(hash, e.id), e.x), e.y), e.velocity);
            ++live;
        });
        if (live != size) std::abort();
        for (const auto &event : events) hash = mix(hash, arena.at(event.current).id);
        return hash;
    }
};

int main(int argc, char **argv) {
    if (argc != 4) return 2;
    World world(static_cast<uint32_t>(std::strtoul(argv[1], nullptr, 10)));
    auto warmup = std::strtoul(argv[2], nullptr, 10);
    std::vector<uint64_t> frames(std::strtoul(argv[3], nullptr, 10));
    for (unsigned long i = 0; i < warmup; ++i) world.step();
    for (auto &frame : frames) {
        auto start = std::chrono::steady_clock::now();
        world.step();
        frame = std::chrono::duration_cast<std::chrono::nanoseconds>(
            std::chrono::steady_clock::now() - start).count();
    }
    std::printf("%016" PRIx64 "\n", world.checksum());
    for (auto frame : frames) std::printf("%" PRIu64 "\n", frame);
}
