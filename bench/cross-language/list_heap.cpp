// Separate requested-live-bytes probe for unmodified C++ and the matched arena.
#include <any>
#include <cstddef>
#include <cstdio>
#include <cstdlib>
#include <new>

namespace {
struct alignas(std::max_align_t) Header { std::size_t size; bool counted; };
bool tracking = false;
std::size_t live = 0, peak = 0;
}
void *operator new(std::size_t n) {
    auto *h = static_cast<Header *>(std::malloc(sizeof(Header) + n));
    if (!h) throw std::bad_alloc();
    h->size = n; h->counted = tracking;
    if (tracking) { live += n; if (live > peak) peak = live; }
    return h + 1;
}
void operator delete(void *p) noexcept {
    if (!p) return;
    auto *h = static_cast<Header *>(p) - 1;
    if (h->counted) live -= h->size;
    std::free(h);
}
void operator delete(void *p, std::size_t) noexcept { ::operator delete(p); }
void *operator new[](std::size_t n) { return ::operator new(n); }
void operator delete[](void *p) noexcept { ::operator delete(p); }
void operator delete[](void *p, std::size_t) noexcept { ::operator delete(p); }

#if defined(LIST_UPSTREAM)
#include "list.h"
#else
#include "list_arena.hpp"
#endif
int main() {
    tracking = true;
#if defined(LIST_UPSTREAM)
    auto result = std::any_cast<int32_t>(List{}.benchmark());
#else
    auto result = ArenaList{}.run();
#endif
    tracking = false;
    if (result != 10 || live != 0 || peak == 0) return 1;
    std::printf("{\"result\":%llu,\"peak_heap_bytes\":%zu}\n",
                static_cast<unsigned long long>(result), peak);
}
