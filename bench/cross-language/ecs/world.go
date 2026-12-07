package main

import (
	"bufio"
	"fmt"
	"os"
	"strconv"
	"time"
)

const width = 256
const lanes = 4 * width
const nilIndex = ^uint32(0)

type handle struct{ index, generation uint32 }
type entity struct{ id, x, y, velocity uint32 }
type lane struct{ current, retired handle }

type arena struct {
	slots       []entity
	generations []uint32
	high        uint32
	freeHead    uint32
}

func spawn(id uint32) entity {
	return entity{id, id * 3, id * 5, 1 + id%31}
}

func (a *arena) live(h handle) bool {
	return h.index < a.high && h.generation&1 != 0 && a.generations[h.index] == h.generation
}

func (a *arena) at(h handle) *entity {
	if !a.live(h) {
		panic("stale handle")
	}
	return &a.slots[h.index]
}

func (a *arena) release(h handle) bool {
	if !a.live(h) {
		return false
	}
	a.generations[h.index]++
	if a.generations[h.index] != nilIndex-1 {
		a.slots[h.index].id = a.freeHead
		a.freeHead = h.index
	}
	return true
}

func (a *arena) allocate(e entity) handle {
	i := a.freeHead
	if i == nilIndex {
		i = a.high
		a.high++
	} else {
		a.freeHead = a.slots[i].id
	}
	a.slots[i] = e
	a.generations[i]++
	return handle{i, a.generations[i]}
}

type world struct {
	arena              arena
	events             [lanes]lane
	size, tick         uint32
	accepted, rejected uint64
}

func newWorld(size uint32) *world {
	w := &world{size: size, arena: arena{
		slots: make([]entity, size), generations: make([]uint32, size), freeHead: nilIndex,
	}}
	stride := size / lanes
	for i := uint32(0); i < size; i++ {
		h := w.arena.allocate(spawn(i))
		if i < stride*lanes && i%stride == 0 {
			w.events[i/stride].current = h
		}
	}
	return w
}

func (w *world) step() {
	a := &w.arena
	bucket := w.tick % 4 * width
	if w.tick != 0 {
		previous := (bucket + 3*width) % lanes
		for _, event := range w.events[previous : previous+width] {
			a.at(event.current).velocity += 7
			w.accepted++
		}
	}
	due := w.events[bucket : bucket+width]
	for _, event := range due {
		if event.retired.generation != 0 {
			if a.release(event.retired) {
				panic("stale release succeeded")
			}
			w.rejected++
		}
	}
	for i := range due {
		h := due[i].current
		if !a.release(h) {
			panic("live release failed")
		}
		due[i].retired = h
	}
	for i := range due {
		due[i].current = a.allocate(spawn(w.size + w.tick*width + uint32(i)))
	}
	for i := uint32(0); i < a.high; i++ {
		if gen := a.generations[i]; gen&1 != 0 {
			e := a.at(handle{i, gen})
			e.x += e.velocity
			e.y += e.x
		}
	}
	w.tick++
}

func mix(hash, value uint64) uint64 {
	return (hash ^ value) * 1099511628211
}

func (w *world) checksum() uint64 {
	hash := mix(mix(mix(14695981039346656037, uint64(w.tick)), w.accepted), w.rejected)
	a := &w.arena
	count := uint32(0)
	for i := uint32(0); i < a.high; i++ {
		if gen := a.generations[i]; gen&1 != 0 {
			e := a.at(handle{i, gen})
			for _, word := range [4]uint32{e.id, e.x, e.y, e.velocity} {
				hash = mix(hash, uint64(word))
			}
			count++
		}
	}
	if count != w.size {
		panic("incorrect live count")
	}
	for _, event := range w.events {
		hash = mix(hash, uint64(a.at(event.current).id))
	}
	return hash
}

func main() {
	if len(os.Args) != 4 {
		panic("expected ENTITIES WARMUP TICKS")
	}
	var args [3]uint64
	for i, arg := range os.Args[1:] {
		var err error
		args[i], err = strconv.ParseUint(arg, 10, 32)
		if err != nil {
			panic(err)
		}
	}
	w := newWorld(uint32(args[0]))
	frames := make([]int64, args[2])
	for i := uint64(0); i < args[1]; i++ {
		w.step()
	}
	for i := range frames {
		start := time.Now()
		w.step()
		frames[i] = time.Since(start).Nanoseconds()
	}
	out := bufio.NewWriter(os.Stdout)
	fmt.Fprintf(out, "%016x\n", w.checksum())
	for _, frame := range frames {
		fmt.Fprintln(out, frame)
	}
	if err := out.Flush(); err != nil {
		panic(err)
	}
}
