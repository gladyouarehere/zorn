// Arena port of Are We Fast Yet's Towers benchmark (MIT, see AWFY-LICENSE.md).
#include <array>
#include <cstdint>
#include <optional>
#include <stdexcept>
#include <vector>

namespace {

struct DiskHandle {
    uint32_t index, generation;
};

struct ArenaDisk {
    uint32_t size;
    std::optional<DiskHandle> next;
};

class DiskArena {
    static constexpr uint32_t nil = UINT32_MAX;
    std::vector<ArenaDisk> slots;
    std::vector<uint32_t> generations;
    uint32_t free_head = nil;
    uint32_t live = 0;

public:
    DiskHandle allocate(uint32_t size) {
        uint32_t index;
        if (free_head == nil) {
            if (slots.size() == slots.capacity()) {
                const auto capacity = slots.empty() ? 8 : 2 * slots.size();
                slots.reserve(capacity);
                generations.reserve(capacity);
            }
            index = static_cast<uint32_t>(slots.size());
            slots.push_back({size, std::nullopt});
            generations.push_back(0);
        } else {
            index = free_head;
            free_head = slots[index].size;
            slots[index] = {size, std::nullopt};
        }
        ++live;
        return {index, ++generations[index]};
    }

    ArenaDisk &get(DiskHandle handle) {
        if (handle.index >= generations.size() || !(handle.generation & 1) ||
            generations[handle.index] != handle.generation) {
            throw std::logic_error("Towers: stale disk handle");
        }
        return slots[handle.index];
    }

    void release(DiskHandle handle) {
        auto &slot = get(handle);
        // A freed slot stores the next free index in its size field.
        slot.size = free_head;
        free_head = handle.index;
        ++generations[handle.index];
        --live;
    }

    bool empty() const { return live == 0; }
};

class ArenaTowers {
    DiskArena disks;
    std::array<std::optional<DiskHandle>, 3> piles{};
    uint64_t moves = 0;

    void push(DiskHandle disk, uint32_t pile) {
        auto top = piles.at(pile);
        auto &slot = disks.get(disk);
        if (top && slot.size >= disks.get(*top).size) {
            throw std::logic_error("Towers: larger disk on smaller disk");
        }
        slot.next = top;
        piles[pile] = disk;
    }

    DiskHandle pop(uint32_t pile) {
        auto top = piles.at(pile).value();
        auto &slot = disks.get(top);
        piles[pile] = slot.next;
        slot.next.reset();
        return top;
    }

    void move_top_disk(uint32_t from, uint32_t to) {
        push(pop(from), to);
        ++moves;
    }

    void move_disks(uint32_t count, uint32_t from, uint32_t to) {
        if (count == 1) {
            move_top_disk(from, to);
        } else {
            uint32_t spare = 3 - from - to;
            move_disks(count - 1, from, spare);
            move_top_disk(from, to);
            move_disks(count - 1, spare, to);
        }
    }

    void free_disk(uint32_t pile, uint32_t expected_size) {
        auto disk = pop(pile);
        if (disks.get(disk).size != expected_size) {
            throw std::logic_error("Towers: incorrect final disk order");
        }
        disks.release(disk);
    }

public:
    uint64_t run() {
        for (uint32_t offset = 0; offset < 14; ++offset) {
            push(disks.allocate(13 - offset), 0);
        }
        move_disks(13, 0, 1);
        free_disk(0, 13);
        for (uint32_t size = 0; size < 13; ++size) {
            free_disk(1, size);
        }
        if (piles[0] || piles[1] || piles[2] || !disks.empty()) {
            throw std::logic_error("Towers: arena did not reclaim every disk");
        }
        return moves;
    }
};

} // namespace
