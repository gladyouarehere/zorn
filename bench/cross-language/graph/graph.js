'use strict';
function width(n) {
    const widths = {16 : 4, 100 : 10, 10000 : 100, 50000 : 200, 200000 : 400};
    if (!(n in widths))
        throw Error('size');
    return widths[n];
}
function wall(v, w) { return Math.floor(v / w) !== 0 && v % w !== w - 1 && (v * 31 + 12345) % 7 === 0; }
function less(a, b) { return a[0] < b[0] || a[0] === b[0] && a[1] < b[1]; }
function push(heap, item) {
    let i = heap.length;
    heap.push(item);
    while (i > 0) {
        const p = Math.floor((i - 1) / 2);
        if (!less(item, heap[p]))
            break;
        heap[i] = heap[p];
        i = p;
    }
    heap[i] = item;
}
function pop(heap) {
    const last = heap.pop();
    if (!heap.length)
        return last;
    const result = heap[0];
    let i = 0;
    while (i * 2 + 1 < heap.length) {
        let c = i * 2 + 1;
        if (c + 1 < heap.length && less(heap[c + 1], heap[c]))
            c++;
        if (!less(heap[c], last))
            break;
        heap[i] = heap[c];
        i = c;
    }
    heap[i] = last;
    return result;
}
function run(n, mode) {
    const w = width(n), g = Array.from({length : n}, () => []);
    let seed = 12345;
    for (let i = 0; i < n; i++) {
        if (mode === 4) {
            if (!wall(i, w)) {
                if (i >= w && !wall(i - w, w))
                    g[i].push([ i - w, 1 ]);
                if (i % w + 1 < w && !wall(i + 1, w))
                    g[i].push([ i + 1, 1 ]);
                if (i + w < n && !wall(i + w, w))
                    g[i].push([ i + w, 1 ]);
                if (i % w > 0 && !wall(i - 1, w))
                    g[i].push([ i - 1, 1 ]);
            }
        } else {
            if (mode !== 3)
                g[i].push([ (i + 1) % n, (i * 17 + 12345) % 9 + 1 ]);
            for (let k = 0; k < 3; k++) {
                seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
                const a = seed;
                seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
                if (mode === 3) {
                    if (i + 1 < n)
                        g[i].push([ i + 1 + a % (n - i - 1), 1 ]);
                } else
                    g[i].push([ a % n, seed % 9 + 1 ]);
            }
        }
    }
    const order = [], path = [];
    let checksum = 0;
    if (mode === 0 || mode === 4) {
        const dist = new Uint32Array(n);
        dist.fill(1073741823);
        dist[0] = 0;
        const seen = new Uint8Array(n), previous = new Uint32Array(n), heap = [];
        const h = i => w - 1 - i % w + Math.floor(n / w) - 1 - Math.floor(i / w);
        push(heap, [ mode === 4 ? h(0) : 0, 0, 0 ]);
        while (heap.length) {
            const [, v, d] = pop(heap);
            if (seen[v] || d !== dist[v])
                continue;
            seen[v] = 1;
            order.push(v);
            if (mode === 4 && v === n - 1)
                break;
            for (const [to, weight] of g[v]) {
                const next = d + weight;
                if (next < dist[to]) {
                    dist[to] = next;
                    if (mode === 4)
                        previous[to] = v;
                    push(heap, [ next + (mode === 4 ? h(to) : 0), to, next ]);
                }
            }
        }
        if (mode === 4) {
            checksum = dist[n - 1];
            for (let v = n - 1; v !== 0; v = previous[v])
                path.push(v);
            path.push(0);
            path.reverse();
        } else
            for (let i = 0; i < n; i++)
                checksum += (i + 1) * dist[i];
    } else {
        const q = [], seen = new Uint8Array(n), degree = new Uint32Array(n);
        let head = 0;
        if (mode === 3) {
            for (const edges of g)
                for (const [to] of edges)
                    degree[to]++;
            for (let i = 0; i < n; i++)
                if (degree[i] === 0)
                    q.push(i);
        } else {
            seen[0] = 1;
            q.push(0);
        }
        while (head < q.length) {
            const v = mode === 2 ? q.pop() : q[head++];
            order.push(v);
            for (const [to] of g[v]) {
                if (mode === 3) {
                    if (--degree[to] === 0)
                        q.push(to);
                } else if (!seen[to]) {
                    seen[to] = 1;
                    q.push(to);
                }
            }
        }
        checksum = order.length;
    }
    return {checksum, order, path};
}
const n = Number(process.argv[2]), mode = Number(process.argv[3]), start = process.hrtime.bigint(),
      result = run(n, mode);
result.elapsed_ns = Number(process.hrtime.bigint() - start);
console.log(JSON.stringify(result));
