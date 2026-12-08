// Graph benchmark. All links are handles into an arena; sequences index the
// vertices and implement the work queues, heap, and observable visit order.
struct Vertex {
    id: u32,
    edges: [Option<Handle<Vertex>>; 4],
    weights: [u32; 4],
    distance: u32,
    previous: Option<Handle<Vertex>>,
    seen: bool,
    indegree: u32,
}
struct HeapItem { vertex: Handle<Vertex>, id: u32, key: u32, distance: u32 }
struct Graph {
    nodes: Arena<Vertex>,
    index: Seq<Handle<Vertex>>,
    heap: Seq<HeapItem>,
    queue: Seq<Handle<Vertex>>,
}
struct State { size: u32, mode: u32, checksum: u64, order: Seq<u32>, path: Seq<u32> }
cell graph { state: State; caps: []; }
fn graph.init() -> State {
    return State { size: 16, mode: 0, checksum: 0, order: seq_new(), path: seq_new() };
}
fn next_random(inout seed: u32) -> u32 {
    seed = wrapping_add(wrapping_mul(seed, 1664525u32), 1013904223u32);
    return seed;
}
fn width(size: u32) -> u32 {
    if size == 16 { return 4; }
    if size == 100 { return 10; }
    if size == 10000 { return 100; }
    if size == 50000 { return 200; }
    if size == 200000 { return 400; }
    assert false;
    return 0;
}
fn blocked(id: u32, w: u32) -> bool {
    return id / w != 0 && id % w != w - 1 && (id * 31 + 12345) % 7 == 0;
}
fn link(inout g: Graph, from: Handle<Vertex>, slot: usize, target: u32, weight: u32, dag: bool) -> void {
    let to = seq_get(in g.index, cast<usize>(target));
    g.nodes[from].edges[slot] = Some(to);
    g.nodes[from].weights[slot] = weight;
    if dag { g.nodes[to].indegree += 1; }
}
fn create(inout g: Graph, n: u32, mode: u32) -> void {
    for i in 0u32..n {
        let v = arena_alloc(inout g.nodes, Vertex { id: i, edges: [None; 4], weights: [0; 4],
                                                    distance: 1073741823, previous: None, seen: false, indegree: 0 });
        seq_push(inout g.index, v);
    }
    let mut random = 12345u32;
    for i in 0u32..n {
        let from = seq_get(in g.index, cast<usize>(i));
        if mode == 4 {
            let w = width(n);
            let x = i % w;
            if !blocked(i, w) {
                if i >= w && !blocked(i - w, w) { link(inout g, from, 0, i - w, 1, false); }
                if x + 1 < w && !blocked(i + 1, w) { link(inout g, from, 1, i + 1, 1, false); }
                if i + w < n && !blocked(i + w, w) { link(inout g, from, 2, i + w, 1, false); }
                if x > 0 && !blocked(i - 1, w) { link(inout g, from, 3, i - 1, 1, false); }
            }
        } else {
            if mode != 3 { link(inout g, from, 0, (i + 1) % n, (i * 17 + 12345) % 9 + 1, false); }
            for k in 1usize..4usize {
                let a = next_random(inout random);
                let b = next_random(inout random);
                if mode == 3 {
                    if i + 1 < n { link(inout g, from, k, i + 1 + a % (n - i - 1), 1, true); }
                } else {
                    link(inout g, from, k, a % n, b % 9 + 1, false);
                }
            }
        }
    }
}
fn less(a: HeapItem, b: HeapItem) -> bool {
    return a.key < b.key || (a.key == b.key && a.id < b.id);
}
fn heap_push(inout g: Graph, item: HeapItem) -> void {
    seq_push(inout g.heap, item);
    let mut i = seq_len(in g.heap) - 1;
    while i > 0 {
        let p = (i - 1) / 2;
        let parent = seq_get(in g.heap, p);
        if !less(item, parent) { break; }
        g.heap[i] = parent;
        i = p;
    }
    g.heap[i] = item;
}
fn heap_pop(inout g: Graph) -> HeapItem {
    let last = seq_remove(inout g.heap, seq_len(in g.heap) - 1);
    if seq_len(in g.heap) == 0 { return last; }
    let result = seq_get(in g.heap, 0);
    let mut i = 0usize;
    let len = seq_len(in g.heap);
    while i * 2 + 1 < len {
        let mut child = i * 2 + 1;
        if child + 1 < len && less(seq_get(in g.heap, child + 1), seq_get(in g.heap, child)) { child += 1; }
        let value = seq_get(in g.heap, child);
        if !less(value, last) { break; }
        g.heap[i] = value;
        i = child;
    }
    g.heap[i] = last;
    return result;
}
fn heuristic(id: u32, n: u32) -> u32 {
    let w = width(n);
    return w - 1 - id % w + n / w - 1 - id / w;
}
fn shortest(inout g: Graph, inout s: State) -> void {
    let start = seq_get(in g.index, 0);
    g.nodes[start].distance = 0;
    let mut h = 0u32;
    if s.mode == 4 { h = heuristic(0, s.size); }
    heap_push(inout g, HeapItem { vertex: start, id: 0, key: h, distance: 0 });
    while seq_len(in g.heap) > 0 {
        let item = heap_pop(inout g);
        let v = item.vertex;
        if g.nodes[v].seen || item.distance != g.nodes[v].distance { continue; }
        g.nodes[v].seen = true;
        seq_push(inout s.order, item.id);
        if s.mode == 4 && item.id == s.size - 1 { break; }
        for k in 0usize..4usize {
            let edge = g.nodes[v].edges[k];
            if is_some(edge) {
                let to = unwrap(edge);
                let candidate = item.distance + g.nodes[v].weights[k];
                if candidate < g.nodes[to].distance {
                    g.nodes[to].distance = candidate;
                    if s.mode == 4 { g.nodes[to].previous = Some(v); }
                    let id = g.nodes[to].id;
                    let mut key = candidate;
                    if s.mode == 4 { key += heuristic(id, s.size); }
                    heap_push(inout g, HeapItem { vertex: to, id: id, key: key, distance: candidate });
                }
            }
        }
    }
    if s.mode == 4 {
        let goal = seq_get(in g.index, cast<usize>(s.size - 1));
        s.checksum = cast<u64>(g.nodes[goal].distance);
        let mut current = goal;
        while g.nodes[current].id != 0 {
            seq_push(inout s.path, g.nodes[current].id);
            current = unwrap(g.nodes[current].previous);
        }
        seq_push(inout s.path, 0);
        let mut left = 0usize;
        let mut right = seq_len(in s.path) - 1;
        while left < right {
            let a = seq_get(in s.path, left);
            let b = seq_get(in s.path, right);
            s.path[left] = b;
            s.path[right] = a;
            left += 1;
            right -= 1;
        }
    } else {
        let mut total = 0u64;
        for i in 0u32..s.size {
            let v = seq_get(in g.index, cast<usize>(i));
            total += (cast<u64>(i) + 1) * cast<u64>(g.nodes[v].distance);
        }
        s.checksum = total;
    }
}
fn traversal(inout g: Graph, inout s: State) -> void {
    let mut head = 0usize;
    if s.mode == 3 {
        for i in 0u32..s.size {
            let v = seq_get(in g.index, cast<usize>(i));
            if g.nodes[v].indegree == 0 { seq_push(inout g.queue, v); }
        }
    } else {
        let start = seq_get(in g.index, 0);
        g.nodes[start].seen = true;
        seq_push(inout g.queue, start);
    }
    while head < seq_len(in g.queue) {
        let mut v = seq_get(in g.queue, head);
        if s.mode == 2 {
            v = seq_remove(inout g.queue, seq_len(in g.queue) - 1);
        } else { head += 1; }
        seq_push(inout s.order, g.nodes[v].id);
        for k in 0usize..4usize {
            let edge = g.nodes[v].edges[k];
            if is_some(edge) {
                let to = unwrap(edge);
                if s.mode == 3 {
                    g.nodes[to].indegree -= 1;
                    if g.nodes[to].indegree == 0 { seq_push(inout g.queue, to); }
                } else if !g.nodes[to].seen {
                    g.nodes[to].seen = true;
                    seq_push(inout g.queue, to);
                }
            }
        }
    }
    s.checksum = cast<u64>(seq_len(in s.order));
}
fn graph.step(inout s: State, dt: f64) -> void {
    assert s.mode <= 4;
    s.order = seq_new();
    s.path = seq_new();
    s.checksum = 0;
    let mut g = Graph { nodes: arena_new(), index: seq_new(), heap: seq_new(), queue: seq_new() };
    create(inout g, s.size, s.mode);
    if s.mode == 0 || s.mode == 4 { shortest(inout g, inout s); }
    else { traversal(inout g, inout s); }
}
