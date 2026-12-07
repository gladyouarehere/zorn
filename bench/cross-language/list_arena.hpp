// Matched arena port of Are We Fast Yet's List (MIT, see AWFY-LICENSE.md).
#include <cstdint>
#include <optional>
#include <stdexcept>
#include <vector>

namespace {
struct ListHandle { uint32_t index, generation; };
struct ListNode { uint32_t value; std::optional<ListHandle> next; };
class ListArena {
    static constexpr uint32_t nil = UINT32_MAX;
    std::vector<ListNode> slots;
    std::vector<uint32_t> generations;
    uint32_t free_head = nil, live = 0;
public:
    ListHandle allocate(uint32_t value, std::optional<ListHandle> next) {
        uint32_t index;
        if (free_head == nil) {
            if (slots.size() == slots.capacity()) {
                auto capacity = slots.empty() ? 8 : 2 * slots.size();
                slots.reserve(capacity);
                generations.reserve(capacity);
            }
            index = static_cast<uint32_t>(slots.size());
            slots.push_back({value, next});
            generations.push_back(0);
        } else {
            index = free_head;
            free_head = slots[index].value;
            slots[index] = {value, next};
        }
        ++live;
        return {index, ++generations[index]};
    }
    const ListNode &get(ListHandle h) const {
        if (h.index >= generations.size() || !(h.generation & 1) || generations[h.index] != h.generation)
            throw std::logic_error("List: stale node handle");
        return slots[h.index];
    }
    void set_next(ListHandle h, std::optional<ListHandle> next) {
        get(h);
        slots[h.index].next = next;
    }
    void release(ListHandle h) {
        get(h);
        slots[h.index].value = free_head;
        free_head = h.index;
        ++generations[h.index];
        --live;
    }
    bool empty() const { return live == 0; }
};
class ArenaList {
    using Link = std::optional<ListHandle>;
    ListArena nodes;
    Link make_list(uint32_t n) {
        if (!n) return std::nullopt;
        auto node = nodes.allocate(n, std::nullopt);
        auto next = make_list(n - 1);
        nodes.set_next(node, next);
        return node;
    }
    bool shorter(Link x, Link y) const {
        while (y) {
            if (!x) return true;
            x = nodes.get(*x).next;
            y = nodes.get(*y).next;
        }
        return false;
    }
    Link tail(Link x, Link y, Link z) const {
        if (shorter(y, x)) {
            auto a = tail(nodes.get(x.value()).next, y, z);
            auto b = tail(nodes.get(y.value()).next, z, x);
            auto c = tail(nodes.get(z.value()).next, x, y);
            return tail(a, b, c);
        }
        return z;
    }
    uint64_t length(Link x) const {
        uint64_t n = 0;
        while (x) { x = nodes.get(*x).next; ++n; }
        return n;
    }
    void release_list(Link x) {
        while (x) { auto h = *x; x = nodes.get(h).next; nodes.release(h); }
    }
public:
    uint64_t run() {
        auto x = make_list(15), y = make_list(10), z = make_list(6);
        auto result = length(tail(x, y, z));
        release_list(x); release_list(y); release_list(z);
        if (!nodes.empty() || result != 10) throw std::logic_error("List oracle mismatch");
        return result;
    }
};
}
