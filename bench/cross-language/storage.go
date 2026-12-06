// Port of Are We Fast Yet's Storage benchmark (MIT, see AWFY-LICENSE.md).
package main

import (
	"encoding/json"
	"os"
	"runtime"
	"strconv"
	"time"
)

type node struct{ children []*node }

func build(depth int, seed *uint32, count *int, slots *int) *node {
	(*count)++
	length := 4
	if depth == 1 {
		*seed = (*seed*1309 + 13849) & 65535
		length = int(*seed%10 + 1)
		*slots += length
	}
	root := &node{children: make([]*node, length)}
	if depth > 1 {
		for i := range root.children {
			root.children[i] = build(depth-1, seed, count, slots)
		}
	}
	return root
}

func kernel() int {
	var seed uint32 = 74755
	count, slots := 0, 0
	root := build(7, &seed, &count, &slots)
	runtime.KeepAlive(root)
	if seed != 37891 || count != 5461 || slots != 22420 {
		panic("Storage oracle mismatch")
	}
	return count
}

func main() {
	warmup, err := strconv.Atoi(os.Args[1])
	if err != nil || warmup < 0 {
		panic("invalid warmup")
	}
	samples, err := strconv.Atoi(os.Args[2])
	if err != nil || samples < 1 {
		panic("invalid samples")
	}
	first := kernel()
	for range warmup {
		kernel()
	}
	times := make([]int64, samples)
	last := 0
	for i := range times {
		start := time.Now()
		last = kernel()
		times[i] = time.Since(start).Nanoseconds()
	}
	if err := json.NewEncoder(os.Stdout).Encode(map[string]any{
		"result": first, "result_final": last, "ns_per_step": times,
	}); err != nil {
		panic(err)
	}
}
