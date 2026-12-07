"""Independent graph specification and correctness oracle (not timed)."""
from collections import deque
from heapq import heappop, heappush

SIZES = (16, 100, 10000, 50000, 200000)
MODES = ("dijkstra", "bfs", "dfs", "topological", "astar")
WIDTH = {16: 4, 100: 10, 10000: 100, 50000: 200, 200000: 400}


def neighbors(n, mode):
    """Materialize the specified graph independently of the timed ports."""
    result = [[] for _ in range(n)]
    if mode == "astar":
        w = WIDTH[n]
        def wall(v):
            row, col = divmod(v, w)
            return row != 0 and col != w - 1 and (v * 31 + 12345) % 7 == 0
        for v in range(n):
            row, col = divmod(v, w)
            candidates = (v - w if row else -1, v + 1 if col + 1 < w else -1,
                          v + w if v + w < n else -1, v - 1 if col else -1)
            if not wall(v):
                result[v].extend((u, 1) for u in candidates if u >= 0 and not wall(u))
        return result
    seed = 12345
    for v in range(n):
        if mode != "topological":
            result[v].append(((v + 1) % n, (v * 17 + 12345) % 9 + 1))
        for _ in range(3):
            seed = (seed * 1664525 + 1013904223) & 0xffffffff
            destination = seed
            seed = (seed * 1664525 + 1013904223) & 0xffffffff
            if mode == "topological":
                if v + 1 < n:
                    result[v].append((v + 1 + destination % (n - v - 1), 1))
            else:
                result[v].append((destination % n, seed % 9 + 1))
    return result


def solve(n, mode):
    graph = neighbors(n, mode)
    order = []
    path = []
    if mode in ("dijkstra", "astar"):
        inf = 1073741823
        distances = [inf] * n
        distances[0] = 0
        settled = bytearray(n)
        previous = [-1] * n
        w = WIDTH[n]
        def heuristic(v):
            row, col = divmod(v, w)
            return w - 1 - col + n // w - 1 - row
        queue = [(heuristic(0) if mode == "astar" else 0, 0, 0)]
        while queue:
            _, v, d = heappop(queue)
            if settled[v] or d != distances[v]:
                continue
            settled[v] = 1
            order.append(v)
            if mode == "astar" and v == n - 1:
                break
            for u, weight in graph[v]:
                alt = d + weight
                if alt < distances[u]:
                    distances[u] = alt
                    if mode == "astar":
                        previous[u] = v
                    heappush(queue, (alt + (heuristic(u) if mode == "astar" else 0), u, alt))
        checksum = distances[-1] if mode == "astar" else sum((i + 1) * d for i, d in enumerate(distances))
        if mode == "astar":
            v = n - 1
            while v != -1:
                path.append(v)
                v = previous[v]
            path.reverse()
    else:
        if mode == "topological":
            indegree = [0] * n
            for edges in graph:
                for dest, _ in edges:
                    indegree[dest] += 1
            queue = deque(i for i, degree in enumerate(indegree) if degree == 0)
        else:
            queue = deque([0])
            seen = bytearray(n)
            seen[0] = 1
        while queue:
            v = queue.pop() if mode == "dfs" else queue.popleft()
            order.append(v)
            for u, _ in graph[v]:
                if mode == "topological":
                    indegree[u] -= 1
                    if indegree[u] == 0:
                        queue.append(u)
                elif not seen[u]:
                    seen[u] = 1
                    queue.append(u)
        checksum = len(order)
    return {"checksum": checksum, "order": order, "path": path}
