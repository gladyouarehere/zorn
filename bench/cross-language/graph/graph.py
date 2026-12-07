"""Timed Python port; the separate oracle uses its own graph and traversal code."""
import heapq
import json
import sys
import time


def run(n, mode):
    w = {16: 4, 100: 10, 10000: 100, 50000: 200, 200000: 400}[n]
    vertices = [[] for _ in range(n)]
    seed = 12345
    def wall(v):
        return v // w != 0 and v % w != w - 1 and (v * 31 + 12345) % 7 == 0
    for i in range(n):
        if mode == 4:
            if not wall(i):
                candidates = [i - w if i >= w else -1, i + 1 if i % w + 1 < w else -1,
                              i + w if i + w < n else -1, i - 1 if i % w else -1]
                for v in candidates:
                    if v >= 0 and not wall(v):
                        vertices[i].append((v, 1))
        else:
            if mode != 3:
                vertices[i].append(((i + 1) % n, (i * 17 + 12345) % 9 + 1))
            for _ in range(3):
                seed = (seed * 1664525 + 1013904223) & 0xffffffff
                target = seed
                seed = (seed * 1664525 + 1013904223) & 0xffffffff
                if mode == 3:
                    if i + 1 < n:
                        vertices[i].append((i + 1 + target % (n - i - 1), 1))
                else:
                    vertices[i].append((target % n, seed % 9 + 1))
    order = []
    path = []
    if mode == 0 or mode == 4:
        dist = [1073741823] * n
        done = bytearray(n)
        previous = [-1] * n
        dist[0] = 0
        def h(i):
            return w - 1 - i % w + n // w - 1 - i // w
        heap = [(h(0) if mode == 4 else 0, 0, 0)]
        while heap:
            _, v, d = heapq.heappop(heap)
            if done[v] or d != dist[v]:
                continue
            done[v] = 1
            order.append(v)
            if mode == 4 and v == n - 1:
                break
            for target, weight in vertices[v]:
                new = d + weight
                if new < dist[target]:
                    dist[target] = new
                    if mode == 4:
                        previous[target] = v
                    heapq.heappush(heap, (new + (h(target) if mode == 4 else 0), target, new))
        checksum = dist[-1] if mode == 4 else sum((i + 1) * d for i, d in enumerate(dist))
        if mode == 4:
            v = n - 1
            while v != -1:
                path.append(v)
                v = previous[v]
            path.reverse()
    else:
        queue = []
        if mode == 3:
            degree = [0] * n
            for edges in vertices:
                for target, _ in edges:
                    degree[target] += 1
            queue.extend(i for i, count in enumerate(degree) if count == 0)
        else:
            seen = bytearray(n)
            seen[0] = 1
            queue.append(0)
        head = 0
        while head < len(queue):
            if mode == 2:
                v = queue.pop()
            else:
                v = queue[head]
                head += 1
            order.append(v)
            for target, _ in vertices[v]:
                if mode == 3:
                    degree[target] -= 1
                    if degree[target] == 0:
                        queue.append(target)
                elif not seen[target]:
                    seen[target] = 1
                    queue.append(target)
        checksum = len(order)
    return checksum, order, path


if __name__ == "__main__":
    size, algorithm = map(int, sys.argv[1:])
    start = time.perf_counter_ns()
    checksum, order, path = run(size, algorithm)
    elapsed = time.perf_counter_ns() - start
    print(json.dumps({"checksum": checksum, "elapsed_ns": elapsed, "order": order, "path": path}, separators=(",", ":")))
