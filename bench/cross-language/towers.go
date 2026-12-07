// Port of Are We Fast Yet's Towers benchmark (MIT, see AWFY-LICENSE.md).
package main

type disk struct {
	size int
	next *disk
}

type towers struct {
	piles [3]*disk
	moves int
}

func (t *towers) push(d *disk, pile int) {
	top := t.piles[pile]
	if top != nil && d.size >= top.size {
		panic("Towers: larger disk on smaller disk")
	}
	d.next = top
	t.piles[pile] = d
}

func (t *towers) pop(pile int) *disk {
	top := t.piles[pile]
	if top == nil {
		panic("Towers: empty pile")
	}
	t.piles[pile] = top.next
	top.next = nil
	return top
}

func (t *towers) moveTopDisk(from, to int) {
	t.push(t.pop(from), to)
	t.moves++
}

func (t *towers) moveDisks(count, from, to int) {
	if count == 1 {
		t.moveTopDisk(from, to)
	} else {
		spare := 3 - from - to
		t.moveDisks(count-1, from, spare)
		t.moveTopDisk(from, to)
		t.moveDisks(count-1, spare, to)
	}
}

func towersKernel() int {
	var t towers
	for size := 13; size >= 0; size-- {
		t.push(&disk{size: size}, 0)
	}
	t.moveDisks(13, 0, 1)
	if t.moves != 8191 {
		panic("Towers oracle mismatch")
	}
	return t.moves
}
