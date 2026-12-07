// Richards scheduler derived from Are We Fast Yet? (see AWFY-LICENSE.md).
package main

import (
	"encoding/json"
	"os"
	"strconv"
	"time"
)

type packet struct {
	link                  *packet
	identity, kind, datum int
	data                  [4]int
}

type taskFn interface {
	run(*scheduler, *packet) *task
}
type task struct {
	link                      *task
	identity, priority        int
	input                     *packet
	pending, waiting, holding bool
	fn                        taskFn
}
type idle struct{ control, count int }
type worker struct{ destination, count int }
type handler struct{ work, device *packet }
type device struct{ pending *packet }
type scheduler struct {
	table                  [6]*task
	head, current          *task
	identity, queued, held int
}

func appendPacket(head, p *packet) *packet {
	p.link = nil
	if head == nil {
		return p
	}
	tail := head
	for tail.link != nil {
		tail = tail.link
	}
	tail.link = p
	return head
}
func (s *scheduler) add(id, priority int, input *packet, waiting bool, fn taskFn) {
	t := &task{link: s.head, identity: id, priority: priority, input: input,
		pending: input != nil, waiting: waiting, fn: fn}
	s.head = t
	s.table[id] = t
}
func (s *scheduler) hold() *task {
	s.held++
	s.current.holding = true
	return s.current.link
}
func (s *scheduler) wait() *task {
	s.current.waiting = true
	return s.current
}
func (s *scheduler) release(id int) *task {
	t := s.table[id]
	t.holding = false
	if t.priority > s.current.priority {
		return t
	}
	return s.current
}
func (s *scheduler) queue(p *packet) *task {
	t := s.table[p.identity]
	s.queued++
	p.link = nil
	p.identity = s.identity
	if t.input == nil {
		t.input = p
		t.pending = true
		if t.priority > s.current.priority {
			return t
		}
	} else {
		t.input = appendPacket(t.input, p)
	}
	return s.current
}
func (d *idle) run(s *scheduler, _ *packet) *task {
	d.count--
	if d.count == 0 {
		return s.hold()
	}
	if d.control&1 == 0 {
		d.control /= 2
		return s.release(4)
	}
	d.control = (d.control / 2) ^ 53256
	return s.release(5)
}
func (d *worker) run(s *scheduler, p *packet) *task {
	if p == nil {
		return s.wait()
	}
	if d.destination == 2 {
		d.destination = 3
	} else {
		d.destination = 2
	}
	p.identity = d.destination
	p.datum = 0
	for i := range p.data {
		d.count++
		if d.count > 26 {
			d.count = 1
		}
		p.data[i] = 64 + d.count
	}
	return s.queue(p)
}
func (d *handler) run(s *scheduler, p *packet) *task {
	if p != nil {
		if p.kind == 1 {
			d.work = appendPacket(d.work, p)
		} else {
			d.device = appendPacket(d.device, p)
		}
	}
	work := d.work
	if work == nil {
		return s.wait()
	}
	count := work.datum
	if count >= 4 {
		d.work = work.link
		return s.queue(work)
	}
	dev := d.device
	if dev == nil {
		return s.wait()
	}
	d.device = dev.link
	dev.datum = work.data[count]
	work.datum = count + 1
	return s.queue(dev)
}
func (d *device) run(s *scheduler, p *packet) *task {
	if p == nil {
		p = d.pending
		if p == nil {
			return s.wait()
		}
		d.pending = nil
		return s.queue(p)
	}
	d.pending = p
	return s.hold()
}
func (s *scheduler) schedule() {
	for s.current = s.head; s.current != nil; {
		t := s.current
		if t.holding || (!t.pending && t.waiting) {
			s.current = t.link
			continue
		}
		s.identity = t.identity
		var p *packet
		if t.pending && t.waiting && !t.holding {
			p = t.input
			t.input = p.link
			t.pending = t.input != nil
			t.waiting = false
			t.holding = false
		}
		s.current = t.fn.run(s, p)
	}
}
func kernel(count int) uint64 {
	if count <= 0 {
		panic("invalid idle count")
	}
	var s scheduler
	s.add(0, 0, nil, false, &idle{control: 1, count: count})
	var p *packet
	for range 2 {
		p = &packet{link: p, identity: 1, kind: 1}
	}
	s.add(1, 1000, p, true, &worker{destination: 2})
	p = nil
	for range 3 {
		p = &packet{link: p, identity: 4}
	}
	s.add(2, 2000, p, true, &handler{})
	p = nil
	for range 3 {
		p = &packet{link: p, identity: 5}
	}
	s.add(3, 3000, p, true, &handler{})
	s.add(4, 4000, nil, true, &device{})
	s.add(5, 5000, nil, true, &device{})
	s.schedule()
	return uint64(s.queued)<<32 | uint64(s.held)
}
func arg(i int, min int) int {
	n, err := strconv.Atoi(os.Args[i])
	if err != nil || n < min {
		panic("invalid argument")
	}
	return n
}
func main() {
	warmup, samples, count := arg(1, 0), arg(2, 1), arg(3, 1)
	first := kernel(count)
	for range warmup {
		kernel(count)
	}
	times := make([]int64, samples)
	var last uint64
	for i := range times {
		start := time.Now()
		last = kernel(count)
		times[i] = time.Since(start).Nanoseconds()
	}
	if err := json.NewEncoder(os.Stdout).Encode(map[string]any{"result": first, "result_final": last, "ns_per_step": times}); err != nil {
		panic(err)
	}
}
