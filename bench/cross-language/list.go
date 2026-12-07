// Port of Are We Fast Yet's List benchmark (MIT, see AWFY-LICENSE.md).
package main

type listNode struct {
	value int
	next  *listNode
}

func listMake(n int) *listNode {
	if n == 0 {
		return nil
	}
	node := &listNode{value: n}
	node.next = listMake(n - 1)
	return node
}

func listShorter(x, y *listNode) bool {
	for y != nil {
		if x == nil {
			return true
		}
		x, y = x.next, y.next
	}
	return false
}

func listTail(x, y, z *listNode) *listNode {
	if listShorter(y, x) {
		a := listTail(x.next, y, z)
		b := listTail(y.next, z, x)
		c := listTail(z.next, x, y)
		return listTail(a, b, c)
	}
	return z
}

func listLength(node *listNode) int {
	if node.next == nil {
		return 1
	}
	return 1 + listLength(node.next)
}

func listKernelWithProbe(probe func()) int {
	x, y, z := listMake(15), listMake(10), listMake(6)
	if probe != nil {
		probe()
	}
	result := listTail(x, y, z)
	length := listLength(result)
	if length != 10 {
		panic("List oracle mismatch")
	}
	return length
}
func listKernel() int { return listKernelWithProbe(nil) }
