package main

import (
	"bufio"
	"container/heap"
	"fmt"
	"os"
	"strconv"
	"time"
)

type edge struct{ to, weight int }
type item struct{ key, vertex, distance int }
type priority []item

func (h priority) Len() int { return len(h) }
func (h priority) Less(i, j int) bool {
	return h[i].key < h[j].key || h[i].key == h[j].key && h[i].vertex < h[j].vertex
}
func (h priority) Swap(i, j int) { h[i], h[j] = h[j], h[i] }
func (h *priority) Push(x any)   { *h = append(*h, x.(item)) }
func (h *priority) Pop() any     { old := *h; x := old[len(old)-1]; *h = old[:len(old)-1]; return x }
func width(n int) int {
	switch n {
	case 16:
		return 4
	case 100:
		return 10
	case 10000:
		return 100
	case 50000:
		return 200
	case 200000:
		return 400
	}
	panic("invalid size")
}
func wall(v, w int) bool { return v/w != 0 && v%w != w-1 && (v*31+12345)%7 == 0 }
func run(n, mode int) (uint64, []int, []int) {
	w := width(n)
	var seed uint32 = 12345
	g := make([][]edge, n)
	for i := 0; i < n; i++ {
		if mode == 4 {
			if !wall(i, w) {
				if i >= w && !wall(i-w, w) {
					g[i] = append(g[i], edge{i - w, 1})
				}
				if i%w+1 < w && !wall(i+1, w) {
					g[i] = append(g[i], edge{i + 1, 1})
				}
				if i+w < n && !wall(i+w, w) {
					g[i] = append(g[i], edge{i + w, 1})
				}
				if i%w > 0 && !wall(i-1, w) {
					g[i] = append(g[i], edge{i - 1, 1})
				}
			}
		} else {
			if mode != 3 {
				g[i] = append(g[i], edge{(i + 1) % n, (i*17+12345)%9 + 1})
			}
			for k := 0; k < 3; k++ {
				seed = seed*1664525 + 1013904223
				a := int(seed)
				seed = seed*1664525 + 1013904223
				if mode == 3 {
					if i+1 < n {
						g[i] = append(g[i], edge{i + 1 + a%(n-i-1), 1})
					}
				} else {
					g[i] = append(g[i], edge{a % n, int(seed%9 + 1)})
				}
			}
		}
	}
	order := make([]int, 0, n)
	path := []int{}
	var checksum uint64
	if mode == 0 || mode == 4 {
		dist := make([]int, n)
		seen := make([]bool, n)
		previous := make([]int, n)
		for i := range dist {
			dist[i] = 1073741823
		}
		dist[0] = 0
		h := func(i int) int { return w - 1 - i%w + n/w - 1 - i/w }
		p := &priority{}
		first := 0
		if mode == 4 {
			first = h(0)
		}
		heap.Push(p, item{first, 0, 0})
		for p.Len() > 0 {
			x := heap.Pop(p).(item)
			v := x.vertex
			if seen[v] || x.distance != dist[v] {
				continue
			}
			seen[v] = true
			order = append(order, v)
			if mode == 4 && v == n-1 {
				break
			}
			for _, e := range g[v] {
				next := x.distance + e.weight
				if next < dist[e.to] {
					dist[e.to] = next
					if mode == 4 {
						previous[e.to] = v
					}
					key := next
					if mode == 4 {
						key += h(e.to)
					}
					heap.Push(p, item{key, e.to, next})
				}
			}
		}
		if mode == 4 {
			checksum = uint64(dist[n-1])
			for v := n - 1; v != 0; v = previous[v] {
				path = append(path, v)
			}
			path = append(path, 0)
			for i, j := 0, len(path)-1; i < j; i, j = i+1, j-1 {
				path[i], path[j] = path[j], path[i]
			}
		} else {
			for i, d := range dist {
				checksum += uint64(i+1) * uint64(d)
			}
		}
	} else {
		queue := make([]int, 0, n)
		head := 0
		seen := make([]bool, n)
		degree := make([]int, n)
		if mode == 3 {
			for _, edges := range g {
				for _, e := range edges {
					degree[e.to]++
				}
			}
			for i, d := range degree {
				if d == 0 {
					queue = append(queue, i)
				}
			}
		} else {
			seen[0] = true
			queue = append(queue, 0)
		}
		for head < len(queue) {
			var v int
			if mode == 2 {
				v = queue[len(queue)-1]
				queue = queue[:len(queue)-1]
			} else {
				v = queue[head]
				head++
			}
			order = append(order, v)
			for _, e := range g[v] {
				if mode == 3 {
					degree[e.to]--
					if degree[e.to] == 0 {
						queue = append(queue, e.to)
					}
				} else if !seen[e.to] {
					seen[e.to] = true
					queue = append(queue, e.to)
				}
			}
		}
		checksum = uint64(len(order))
	}
	return checksum, order, path
}
func main() {
	if len(os.Args) != 3 {
		os.Exit(2)
	}
	n, _ := strconv.Atoi(os.Args[1])
	mode, _ := strconv.Atoi(os.Args[2])
	start := time.Now()
	checksum, order, path := run(n, mode)
	elapsed := time.Since(start).Nanoseconds()
	out := bufio.NewWriter(os.Stdout)
	fmt.Fprintf(out, "{\"checksum\":%d,\"elapsed_ns\":%d,\"order\":[", checksum, elapsed)
	for i, v := range order {
		if i > 0 {
			fmt.Fprint(out, ",")
		}
		fmt.Fprint(out, v)
	}
	fmt.Fprint(out, "],\"path\":[")
	for i, v := range path {
		if i > 0 {
			fmt.Fprint(out, ",")
		}
		fmt.Fprint(out, v)
	}
	fmt.Fprintln(out, "]}")
	out.Flush()
}
