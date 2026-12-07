#include <algorithm>
#include <array>
#include <chrono>
#include <cstdint>
#include <cstdlib>
#include <iostream>
#include <queue>
#include <tuple>
#include <vector>
using U = uint32_t;
using Edge = std::pair<U, U>;
struct Result {
    uint64_t checksum;
    std::vector<U> order;
    std::vector<U> path;
};
static U width(U n) {
    switch (n) {
    case 16:
        return 4;
    case 100:
        return 10;
    case 10000:
        return 100;
    case 50000:
        return 200;
    case 200000:
        return 400;
    default:
        std::abort();
    }
}
static bool wall(U v, U w) { return v / w != 0 && v % w != w - 1 && (v * 31 + 12345) % 7 == 0; }
static Result run(U n, U mode) {
    U w = width(n), random = 12345;
    std::vector<std::vector<Edge>> g(n);
    for (U i = 0; i < n; ++i) {
        if (mode == 4) {
            if (!wall(i, w)) {
                if (i >= w && !wall(i - w, w))
                    g[i].emplace_back(i - w, 1);
                if (i % w + 1 < w && !wall(i + 1, w))
                    g[i].emplace_back(i + 1, 1);
                if (i + w < n && !wall(i + w, w))
                    g[i].emplace_back(i + w, 1);
                if (i % w && !wall(i - 1, w))
                    g[i].emplace_back(i - 1, 1);
            }
        } else {
            if (mode != 3)
                g[i].emplace_back((i + 1) % n, (i * 17 + 12345) % 9 + 1);
            for (int k = 0; k < 3; ++k) {
                random = random * 1664525u + 1013904223u;
                U a = random;
                random = random * 1664525u + 1013904223u;
                if (mode == 3) {
                    if (i + 1 < n)
                        g[i].emplace_back(i + 1 + a % (n - i - 1), 1);
                } else
                    g[i].emplace_back(a % n, random % 9 + 1);
            }
        }
    }
    Result r{};
    if (mode == 0 || mode == 4) {
        std::vector<U> dist(n, 1073741823), seen(n), previous(n);
        auto h = [=](U i) { return w - 1 - i % w + n / w - 1 - i / w; };
        using Item = std::tuple<U, U, U>;
        std::priority_queue<Item, std::vector<Item>, std::greater<Item>> heap;
        dist[0] = 0;
        heap.emplace(mode == 4 ? h(0) : 0, 0, 0);
        while (!heap.empty()) {
            auto [key, v, d] = heap.top();
            heap.pop();
            (void)key;
            if (seen[v] || d != dist[v])
                continue;
            seen[v] = 1;
            r.order.push_back(v);
            if (mode == 4 && v == n - 1)
                break;
            for (auto [to, weight] : g[v]) {
                U next = d + weight;
                if (next < dist[to]) {
                    dist[to] = next;
                    if (mode == 4)
                        previous[to] = v;
                    heap.emplace(next + (mode == 4 ? h(to) : 0), to, next);
                }
            }
        }
        if (mode == 4) {
            r.checksum = dist[n - 1];
            for (U v = n - 1; v != 0; v = previous[v])
                r.path.push_back(v);
            r.path.push_back(0);
            std::reverse(r.path.begin(), r.path.end());
        } else
            for (U i = 0; i < n; ++i)
                r.checksum += uint64_t(i + 1) * dist[i];
    } else {
        std::vector<U> queue, seen(n), degree(n);
        size_t head = 0;
        if (mode == 3) {
            for (const auto &edges : g)
                for (auto [to, weight] : edges) {
                    (void)weight;
                    ++degree[to];
                }
            for (U i = 0; i < n; ++i)
                if (!degree[i])
                    queue.push_back(i);
        } else {
            seen[0] = 1;
            queue.push_back(0);
        }
        while (head < queue.size()) {
            U v;
            if (mode == 2) {
                v = queue.back();
                queue.pop_back();
            } else
                v = queue[head++];
            r.order.push_back(v);
            for (auto [to, weight] : g[v]) {
                (void)weight;
                if (mode == 3) {
                    if (--degree[to] == 0)
                        queue.push_back(to);
                } else if (!seen[to]) {
                    seen[to] = 1;
                    queue.push_back(to);
                }
            }
        }
        r.checksum = r.order.size();
    }
    return r;
}
int main(int argc, char **argv) {
    if (argc != 3)
        return 2;
    U n = std::strtoul(argv[1], nullptr, 10), mode = std::strtoul(argv[2], nullptr, 10);
    auto t = std::chrono::steady_clock::now();
    Result r = run(n, mode);
    auto elapsed =
        std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now() - t).count();
    std::cout << "{\"checksum\":" << r.checksum << ",\"elapsed_ns\":" << elapsed << ",\"order\":[";
    for (size_t i = 0; i < r.order.size(); ++i) {
        if (i)
            std::cout << ',';
        std::cout << r.order[i];
    }
    std::cout << "],\"path\":[";
    for (size_t i = 0; i < r.path.size(); ++i) {
        if (i)
            std::cout << ',';
        std::cout << r.path[i];
    }
    std::cout << "]}\n";
}
