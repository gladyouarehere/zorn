const Node = extern struct { to: [4]u32, weight: [4]u32, count: u32, distance: u32, seen: u32, indegree: u32, previous: u32 };
const Item = extern struct { key: u32, vertex: u32, distance: u32 };
fn width(n: u32) u32 {
    return switch (n) {
        16 => 4,
        100 => 10,
        10000 => 100,
        50000 => 200,
        200000 => 400,
        else => unreachable,
    };
}
fn wall(v: u32, w: u32) bool {
    return v / w != 0 and v % w != w - 1 and (v * 31 + 12345) % 7 == 0;
}
fn connect(nodes: [*]Node, from: u32, to: u32, weight: u32, dag: bool) void {
    const pos = nodes[from].count;
    nodes[from].to[pos] = to;
    nodes[from].weight[pos] = weight;
    nodes[from].count += 1;
    if (dag) nodes[to].indegree += 1;
}
fn less(a: Item, b: Item) bool {
    return a.key < b.key or (a.key == b.key and a.vertex < b.vertex);
}
fn push(heap: [*]Item, len: *u32, item: Item) void {
    var i = len.*;
    len.* += 1;
    while (i > 0) {
        const p = (i - 1) / 2;
        if (!less(item, heap[p])) break;
        heap[i] = heap[p];
        i = p;
    }
    heap[i] = item;
}
fn pop(heap: [*]Item, len: *u32) Item {
    len.* -= 1;
    const last = heap[len.*];
    if (len.* == 0) return last;
    const result = heap[0];
    var i: u32 = 0;
    while (i * 2 + 1 < len.*) {
        var child = i * 2 + 1;
        if (child + 1 < len.* and less(heap[child + 1], heap[child])) child += 1;
        if (!less(heap[child], last)) break;
        heap[i] = heap[child];
        i = child;
    }
    heap[i] = last;
    return result;
}
fn heuristic(v: u32, n: u32, w: u32) u32 {
    return w - 1 - v % w + n / w - 1 - v / w;
}
export fn graph_kernel(n: u32, mode: u32, nodes: [*]Node, heap: [*]Item, queue: [*]u32, order: [*]u32, out_len: *u32, path: [*]u32, path_len: *u32) u64 {
    const w = width(n);
    var random: u32 = 12345;
    var i: u32 = 0;
    while (i < n) : (i += 1) {
        nodes[i].distance = 1073741823;
    }
    i = 0;
    while (i < n) : (i += 1) {
        if (mode == 4) {
            if (!wall(i, w)) {
                if (i >= w and !wall(i - w, w)) connect(nodes, i, i - w, 1, false);
                if (i % w + 1 < w and !wall(i + 1, w)) connect(nodes, i, i + 1, 1, false);
                if (i + w < n and !wall(i + w, w)) connect(nodes, i, i + w, 1, false);
                if (i % w > 0 and !wall(i - 1, w)) connect(nodes, i, i - 1, 1, false);
            }
        } else {
            if (mode != 3) connect(nodes, i, (i + 1) % n, (i * 17 + 12345) % 9 + 1, false);
            var k: u32 = 0;
            while (k < 3) : (k += 1) {
                random = random *% 1664525 +% 1013904223;
                const a = random;
                random = random *% 1664525 +% 1013904223;
                if (mode == 3) {
                    if (i + 1 < n) connect(nodes, i, i + 1 + a % (n - i - 1), 1, true);
                } else connect(nodes, i, a % n, random % 9 + 1, false);
            }
        }
    }
    var olen: u32 = 0;
    var checksum: u64 = 0;
    if (mode == 0 or mode == 4) {
        var hlen: u32 = 0;
        nodes[0].distance = 0;
        push(heap, &hlen, Item{ .key = if (mode == 4) heuristic(0, n, w) else 0, .vertex = 0, .distance = 0 });
        while (hlen > 0) {
            const item = pop(heap, &hlen);
            const v = item.vertex;
            if (nodes[v].seen != 0 or item.distance != nodes[v].distance) continue;
            nodes[v].seen = 1;
            order[olen] = v;
            olen += 1;
            if (mode == 4 and v == n - 1) break;
            var k: u32 = 0;
            while (k < nodes[v].count) : (k += 1) {
                const to = nodes[v].to[k];
                const d = item.distance + nodes[v].weight[k];
                if (d < nodes[to].distance) {
                    nodes[to].distance = d;
                    if (mode == 4) nodes[to].previous = v;
                    push(heap, &hlen, Item{ .key = d + (if (mode == 4) heuristic(to, n, w) else 0), .vertex = to, .distance = d });
                }
            }
        }
        if (mode == 4) {
            checksum = nodes[n - 1].distance;
            var v = n - 1;
            var len: u32 = 0;
            while (v != 0) {
                path[len] = v;
                len += 1;
                v = nodes[v].previous;
            }
            path[len] = 0;
            len += 1;
            var left: u32 = 0;
            var right = len - 1;
            while (left < right) : (left += 1) {
                const value = path[left];
                path[left] = path[right];
                path[right] = value;
                right -= 1;
            }
            path_len.* = len;
        } else {
            i = 0;
            while (i < n) : (i += 1) {
                checksum += (@as(u64, i) + 1) * @as(u64, nodes[i].distance);
            }
        }
    } else {
        var qlen: u32 = 0;
        var head: u32 = 0;
        if (mode == 3) {
            i = 0;
            while (i < n) : (i += 1) {
                if (nodes[i].indegree == 0) {
                    queue[qlen] = i;
                    qlen += 1;
                }
            }
        } else {
            nodes[0].seen = 1;
            queue[qlen] = 0;
            qlen += 1;
        }
        while (head < qlen) {
            var v: u32 = undefined;
            if (mode == 2) {
                qlen -= 1;
                v = queue[qlen];
            } else {
                v = queue[head];
                head += 1;
            }
            order[olen] = v;
            olen += 1;
            var k: u32 = 0;
            while (k < nodes[v].count) : (k += 1) {
                const to = nodes[v].to[k];
                if (mode == 3) {
                    nodes[to].indegree -= 1;
                    if (nodes[to].indegree == 0) {
                        queue[qlen] = to;
                        qlen += 1;
                    }
                } else if (nodes[to].seen == 0) {
                    nodes[to].seen = 1;
                    queue[qlen] = to;
                    qlen += 1;
                }
            }
        }
        checksum = olen;
    }
    out_len.* = olen;
    return checksum;
}
