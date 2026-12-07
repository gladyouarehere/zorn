// Port of Are We Fast Yet's Storage benchmark (MIT, see AWFY-LICENSE.md).
package main

import "runtime"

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

func storage() int {
	var seed uint32 = 74755
	count, slots := 0, 0
	root := build(7, &seed, &count, &slots)
	runtime.KeepAlive(root)
	if seed != 37891 || count != 5461 || slots != 22420 {
		panic("Storage oracle mismatch")
	}
	return count
}
