// Go port of the B+ tree key-value and WAL benchmark (see README.md).
//
//	btree memory N ROUNDS
//	btree wal N ROUNDS DIR GROUP
//
// A line-by-line port of btree.c: the same node layout, split, borrow and
// merge rules give the same tree shape. Nodes come from the Go heap and the
// garbage collector reclaims the ones the tree drops.
package main

import (
	"bufio"
	"encoding/binary"
	"io"
	"math"
	"os"
	"slices"
	"strconv"
	"syscall"
	"time"
)

const (
	maxKeys  = 63
	minKeys  = 31
	scanLen  = 100
	page     = 4096
	record   = 32
	torn     = 20
	walMagic = 0x57414C31
	opPut    = 1
	opDel    = 2
	fnvInit  = 2166136261
)

type node struct {
	leaf bool
	n    int
	keys [maxKeys]uint64
	vals [maxKeys]uint64
	kids [maxKeys + 1]*node
	next *node
}

type tree struct {
	root *node
}

var out = bufio.NewWriterSize(os.Stdout, 1<<16)

func die(what string) {
	out.Flush()
	os.Stderr.WriteString("btree: " + what + "\n")
	os.Exit(1)
}

func keyOf(i uint64) uint64         { return (i * 2654435761) & 0xffffffff }
func valOf(k uint64) uint64         { return k ^ 0x5bd1e995 }
func fnv(h uint32, x uint64) uint32 { return (h ^ uint32(x)) * 16777619 }

func newTree() *tree { return &tree{root: &node{leaf: true}} }

// First index i with k < keys[i], or n.
func childIndex(n *node, k uint64) int {
	i := 0
	for i < n.n && k >= n.keys[i] {
		i++
	}
	return i
}

// First index i with keys[i] >= k, or n.
func lowerBound(n *node, k uint64) int {
	i := 0
	for i < n.n && n.keys[i] < k {
		i++
	}
	return i
}

func splitChild(parent *node, i int) {
	c := parent.kids[i]
	r := &node{leaf: c.leaf}
	var sep uint64
	if c.leaf {
		// left keeps 32, right takes 31; the separator is copied up
		for j := 0; j < maxKeys-32; j++ {
			r.keys[j] = c.keys[32+j]
			r.vals[j] = c.vals[32+j]
		}
		r.n = maxKeys - 32
		c.n = 32
		r.next = c.next
		c.next = r
		sep = r.keys[0]
	} else {
		// left keeps 31 keys, key 31 moves up, right takes 31
		for j := 0; j < maxKeys-32; j++ {
			r.keys[j] = c.keys[32+j]
		}
		for j := 0; j <= maxKeys-32; j++ {
			r.kids[j] = c.kids[32+j]
		}
		r.n = maxKeys - 32
		sep = c.keys[31]
		c.n = 31
	}
	for j := parent.n; j > i; j-- {
		parent.keys[j] = parent.keys[j-1]
		parent.kids[j+1] = parent.kids[j]
	}
	parent.keys[i] = sep
	parent.kids[i+1] = r
	parent.n++
}

// Inserts or replaces; returns true when the key was new.
func (t *tree) put(k, v uint64) bool {
	if t.root.n == maxKeys {
		r := &node{}
		r.kids[0] = t.root
		t.root = r
		splitChild(r, 0)
	}
	n := t.root
	for {
		if n.leaf {
			pos := lowerBound(n, k)
			if pos < n.n && n.keys[pos] == k {
				n.vals[pos] = v
				return false
			}
			for j := n.n; j > pos; j-- {
				n.keys[j] = n.keys[j-1]
				n.vals[j] = n.vals[j-1]
			}
			n.keys[pos] = k
			n.vals[pos] = v
			n.n++
			return true
		}
		i := childIndex(n, k)
		if n.kids[i].n == maxKeys {
			splitChild(n, i)
			if k >= n.keys[i] {
				i++
			}
		}
		n = n.kids[i]
	}
}

func (t *tree) get(k uint64) (uint64, bool) {
	n := t.root
	for !n.leaf {
		n = n.kids[childIndex(n, k)]
	}
	pos := lowerBound(n, k)
	if pos < n.n && n.keys[pos] == k {
		return n.vals[pos], true
	}
	return 0, false
}

func borrowLeft(parent *node, i int) {
	l, c := parent.kids[i-1], parent.kids[i]
	for j := c.n; j > 0; j-- {
		c.keys[j] = c.keys[j-1]
	}
	if c.leaf {
		for j := c.n; j > 0; j-- {
			c.vals[j] = c.vals[j-1]
		}
		c.keys[0] = l.keys[l.n-1]
		c.vals[0] = l.vals[l.n-1]
		parent.keys[i-1] = c.keys[0]
	} else {
		for j := c.n + 1; j > 0; j-- {
			c.kids[j] = c.kids[j-1]
		}
		c.keys[0] = parent.keys[i-1]
		c.kids[0] = l.kids[l.n]
		parent.keys[i-1] = l.keys[l.n-1]
	}
	l.n--
	c.n++
}

func borrowRight(parent *node, i int) {
	c, r := parent.kids[i], parent.kids[i+1]
	if c.leaf {
		c.keys[c.n] = r.keys[0]
		c.vals[c.n] = r.vals[0]
		for j := 0; j < r.n-1; j++ {
			r.keys[j] = r.keys[j+1]
			r.vals[j] = r.vals[j+1]
		}
		parent.keys[i] = r.keys[0]
	} else {
		c.keys[c.n] = parent.keys[i]
		c.kids[c.n+1] = r.kids[0]
		parent.keys[i] = r.keys[0]
		for j := 0; j < r.n-1; j++ {
			r.keys[j] = r.keys[j+1]
		}
		for j := 0; j < r.n; j++ {
			r.kids[j] = r.kids[j+1]
		}
	}
	c.n++
	r.n--
}

// Merges kids[i + 1] into kids[i] and drops it.
func merge(parent *node, i int) {
	l, r := parent.kids[i], parent.kids[i+1]
	if l.leaf {
		for j := 0; j < r.n; j++ {
			l.keys[l.n+j] = r.keys[j]
			l.vals[l.n+j] = r.vals[j]
		}
		l.n += r.n
		l.next = r.next
	} else {
		l.keys[l.n] = parent.keys[i]
		for j := 0; j < r.n; j++ {
			l.keys[l.n+1+j] = r.keys[j]
		}
		for j := 0; j <= r.n; j++ {
			l.kids[l.n+1+j] = r.kids[j]
		}
		l.n += 1 + r.n
	}
	for j := i; j < parent.n-1; j++ {
		parent.keys[j] = parent.keys[j+1]
		parent.kids[j+1] = parent.kids[j+2]
	}
	parent.n--
}

// Gives kids[i] (which has minKeys) one more key; returns the index of the
// child that now covers the range kids[i] covered.
func fill(parent *node, i int) int {
	if i > 0 && parent.kids[i-1].n > minKeys {
		borrowLeft(parent, i)
		return i
	}
	if i < parent.n && parent.kids[i+1].n > minKeys {
		borrowRight(parent, i)
		return i
	}
	if i < parent.n {
		merge(parent, i)
		return i
	}
	merge(parent, i-1)
	return i - 1
}

// Removes a key; returns true when it was present.
func (t *tree) del(k uint64) bool {
	n := t.root
	found := false
	for {
		if n.leaf {
			pos := lowerBound(n, k)
			if pos < n.n && n.keys[pos] == k {
				for j := pos; j < n.n-1; j++ {
					n.keys[j] = n.keys[j+1]
					n.vals[j] = n.vals[j+1]
				}
				n.n--
				found = true
			}
			break
		}
		i := childIndex(n, k)
		if n.kids[i].n == minKeys {
			i = fill(n, i)
		}
		n = n.kids[i]
	}
	if !t.root.leaf && t.root.n == 0 {
		t.root = t.root.kids[0]
	}
	return found
}

// Folds up to limit entries with key >= start into *h; returns the count.
func (t *tree) scan(start, limit uint64, h *uint32) uint64 {
	n := t.root
	for !n.leaf {
		n = n.kids[childIndex(n, start)]
	}
	pos := lowerBound(n, start)
	var seen uint64
	for n != nil && seen < limit {
		if pos == n.n {
			n = n.next
			pos = 0
			continue
		}
		*h = fnv(fnv(*h, n.keys[pos]), n.vals[pos])
		pos++
		seen++
	}
	return seen
}

type shape struct {
	height, nodes, leaves, count uint64
	fnv                          uint32
}

func shapeWalk(n *node, depth uint64, s *shape) {
	s.nodes++
	if n.leaf {
		s.leaves++
		if depth > s.height {
			s.height = depth
		}
		return
	}
	for i := 0; i <= n.n; i++ {
		shapeWalk(n.kids[i], depth+1, s)
	}
}

// Height, node and leaf counts, and the full-scan digest.
func (t *tree) shape() shape {
	s := shape{fnv: fnvInit}
	shapeWalk(t.root, 1, &s)
	n := t.root
	for !n.leaf {
		n = n.kids[0]
	}
	for ; n != nil; n = n.next {
		for i := 0; i < n.n; i++ {
			s.fnv = fnv(fnv(s.fnv, n.keys[i]), n.vals[i])
			s.count++
		}
	}
	return s
}

// ---- output -----------------------------------------------------------------

var num [24]byte

func str(s string) { out.WriteString(s) }

func u64(x uint64) { out.Write(strconv.AppendUint(num[:0], x, 10)) }

func u32(x uint32) { u64(uint64(x)) }

func printShape(name string, s shape) {
	str("\"" + name + "\":{\"height\":")
	u64(s.height)
	str(",\"nodes\":")
	u64(s.nodes)
	str(",\"leaves\":")
	u64(s.leaves)
	str(",\"count\":")
	u64(s.count)
	str(",\"fnv\":")
	u32(s.fnv)
	str("}")
}

// Nearest-rank percentiles of n > 0 samples; sorts them.
func printLatency(name string, v []uint64, n uint64) {
	v = v[:n]
	slices.Sort(v)
	str("\"" + name + "\":{\"p50\":")
	u64(v[(500*n+999)/1000-1])
	str(",\"p95\":")
	u64(v[(950*n+999)/1000-1])
	str(",\"p99\":")
	u64(v[(990*n+999)/1000-1])
	str(",\"max\":")
	u64(v[n-1])
	str("}")
}

func since(t0 time.Time) uint64 { return uint64(time.Since(t0)) }

// ---- memory mode ------------------------------------------------------------

func memoryRound(n uint64, latency bool, lat [4][]uint64) {
	t := newTree()
	var ns [5]uint64
	var tick time.Time
	scans := n / scanLen

	t0 := time.Now()
	for i := uint64(0); i < n; i++ {
		if latency {
			tick = time.Now()
		}
		k := keyOf(i)
		if !t.put(k, valOf(k)) {
			die("duplicate insert")
		}
		if latency {
			lat[0][i] = since(tick)
		}
	}
	ns[0] = since(t0)
	inserted := t.shape()

	var hits uint64
	var lookupFnv uint32 = fnvInit
	t0 = time.Now()
	for j := uint64(0); j < n; j++ {
		if latency {
			tick = time.Now()
		}
		var k uint64
		if j%4 == 3 {
			k = keyOf(n + j)
		} else {
			k = keyOf(j)
		}
		if v, ok := t.get(k); ok {
			hits++
			lookupFnv = fnv(lookupFnv, v)
		}
		if latency {
			lat[1][j] = since(tick)
		}
	}
	ns[1] = since(t0)

	var entries uint64
	var scanFnv uint32 = fnvInit
	t0 = time.Now()
	for j := uint64(0); j < scans; j++ {
		if latency {
			tick = time.Now()
		}
		entries += t.scan(keyOf(j*7919%n), scanLen, &scanFnv)
		if latency {
			lat[2][j] = since(tick)
		}
	}
	ns[2] = since(t0)

	var fullFnv uint32 = fnvInit
	t0 = time.Now()
	full := t.scan(0, math.MaxUint64, &fullFnv)
	ns[3] = since(t0)

	var removed uint64
	t0 = time.Now()
	for j := uint64(0); j < n; j += 2 {
		if latency {
			tick = time.Now()
		}
		if t.del(keyOf(j)) {
			removed++
		}
		if latency {
			lat[3][j/2] = since(tick)
		}
	}
	ns[4] = since(t0)
	deleted := t.shape()
	t.root = nil

	str("{\"ns\":{\"insert\":")
	u64(ns[0])
	str(",\"lookup\":")
	u64(ns[1])
	str(",\"scan\":")
	u64(ns[2])
	str(",\"full_scan\":")
	u64(ns[3])
	str(",\"delete\":")
	u64(ns[4])
	str("},\"check\":{")
	printShape("inserted", inserted)
	str(",\"lookup\":{\"hits\":")
	u64(hits)
	str(",\"fnv\":")
	u32(lookupFnv)
	str("},\"scan\":{\"scans\":")
	u64(scans)
	str(",\"entries\":")
	u64(entries)
	str(",\"fnv\":")
	u32(scanFnv)
	str("},\"full_scan\":{\"count\":")
	u64(full)
	str(",\"fnv\":")
	u32(fullFnv)
	str("},\"delete\":{\"removed\":")
	u64(removed)
	str("},")
	printShape("deleted", deleted)
	str("}")
	if latency {
		str(",\"latency\":{")
		printLatency("insert", lat[0], n)
		str(",")
		printLatency("lookup", lat[1], n)
		str(",")
		printLatency("scan", lat[2], scans)
		str(",")
		printLatency("delete", lat[3], (n+1)/2)
		str("}")
	}
	str("}")
}

// ---- WAL mode ---------------------------------------------------------------

type wal struct {
	f                      *os.File
	group                  uint64
	page                   [page]byte
	used                   int
	records, bytes, fsyncs uint64
	syncLat                []uint64
}

var le = binary.LittleEndian

func recordCheck(op uint32, k, v uint64, seq uint32) uint32 {
	var h uint32 = fnvInit
	h = fnv(h, walMagic)
	h = fnv(h, uint64(op))
	h = fnv(h, k&0xffffffff)
	h = fnv(h, k>>32)
	h = fnv(h, v&0xffffffff)
	h = fnv(h, v>>32)
	return fnv(h, uint64(seq))
}

func encode(p []byte, op uint32, k, v uint64, seq uint32) {
	le.PutUint32(p, walMagic)
	le.PutUint32(p[4:], op)
	le.PutUint64(p[8:], k)
	le.PutUint64(p[16:], v)
	le.PutUint32(p[24:], seq)
	le.PutUint32(p[28:], recordCheck(op, k, v, seq))
}

func writeAll(f *os.File, p []byte) {
	if len(p) == 0 {
		return
	}
	if _, err := f.Write(p); err != nil {
		die("WAL write failed")
	}
}

func (w *wal) flush() {
	writeAll(w.f, w.page[:w.used])
	w.bytes += uint64(w.used)
	w.used = 0
}

func (w *wal) sync(latency bool) {
	var tick time.Time
	if latency {
		tick = time.Now()
	}
	w.flush()
	if syscall.Fdatasync(int(w.f.Fd())) != nil {
		die("fdatasync failed")
	}
	if latency {
		w.syncLat[w.fsyncs] = since(tick)
	}
	w.fsyncs++
}

func (w *wal) append(op uint32, k, v uint64, latency bool) {
	encode(w.page[w.used:], op, k, v, uint32(w.records))
	w.used += record
	w.records++
	if w.used == page {
		w.flush()
	}
	if w.group != 0 && w.records%w.group == 0 {
		w.sync(latency)
	}
}

func recoverWal(path string) (s shape, records, tornBytes uint64) {
	f, err := os.Open(path)
	if err != nil {
		die("cannot open the WAL for recovery")
	}
	t := newTree()
	var buf [page + record]byte
	have := 0
	for {
		r, err := f.Read(buf[have : have+page])
		if r == 0 {
			if err == io.EOF {
				break
			}
			if err != nil {
				die("WAL read failed")
			}
			continue
		}
		have += r
		at := 0
		for have-at >= record {
			p := buf[at:]
			op, seq := le.Uint32(p[4:]), le.Uint32(p[24:])
			k, v := le.Uint64(p[8:]), le.Uint64(p[16:])
			if le.Uint32(p) != walMagic || seq != uint32(records) || le.Uint32(p[28:]) != recordCheck(op, k, v, seq) {
				die("corrupt WAL record")
			}
			switch op {
			case opPut:
				t.put(k, v)
			case opDel:
				t.del(k)
			default:
				die("unknown WAL operation")
			}
			records++
			at += record
		}
		copy(buf[:], buf[at:have])
		have -= at
	}
	if f.Close() != nil {
		die("close failed")
	}
	tornBytes = uint64(have)
	s = t.shape()
	return
}

func walRound(n uint64, dir string, group uint64, latency bool, lat, syncLat []uint64) {
	path := dir + "/btree.wal"
	if len(path) >= 4096 {
		die("directory path too long")
	}
	w := &wal{group: group, syncLat: syncLat}
	f, err := os.OpenFile(path, os.O_WRONLY|os.O_CREATE|os.O_TRUNC, 0600)
	if err != nil {
		die("cannot create the WAL")
	}
	w.f = f
	t := newTree()
	var ns [2]uint64
	var tick time.Time
	var m uint64

	t0 := time.Now()
	for i := uint64(0); i < n; i, m = i+1, m+1 {
		if latency {
			tick = time.Now()
		}
		k := keyOf(i)
		w.append(opPut, k, valOf(k), latency)
		t.put(k, valOf(k))
		if latency {
			lat[m] = since(tick)
		}
	}
	for j := uint64(0); j < n; j, m = j+2, m+1 {
		if latency {
			tick = time.Now()
		}
		w.append(opDel, keyOf(j), 0, latency)
		t.del(keyOf(j))
		if latency {
			lat[m] = since(tick)
		}
	}
	if group != 0 && w.records%group != 0 {
		w.sync(latency)
	} else {
		w.flush()
	}
	ns[0] = since(t0)
	live := t.shape()
	t.root = nil

	// The crash: the first torn bytes of the next record reach the file.
	var tail [record]byte
	encode(tail[:], opPut, keyOf(n), valOf(keyOf(n)), uint32(w.records))
	writeAll(w.f, tail[:torn])
	if w.f.Close() != nil {
		die("close failed")
	}

	t0 = time.Now()
	recovered, records, tornBytes := recoverWal(path)
	ns[1] = since(t0)

	str("{\"ns\":{\"wal_write\":")
	u64(ns[0])
	str(",\"recovery\":")
	u64(ns[1])
	str("},\"check\":{\"written\":{\"records\":")
	u64(w.records)
	str(",\"bytes\":")
	u64(w.bytes + torn)
	str(",\"fsyncs\":")
	u64(w.fsyncs)
	str("},")
	printShape("live", live)
	str(",\"recovered\":{\"records\":")
	u64(records)
	str(",\"torn_bytes\":")
	u64(tornBytes)
	str("},")
	printShape("recovered_tree", recovered)
	str("}")
	if latency {
		str(",\"latency\":{")
		printLatency("wal_write", lat, m)
		if group != 0 {
			str(",")
			printLatency("fsync", syncLat, w.fsyncs)
		}
		str("}")
	}
	str("}")
}

func parseU64(s string) uint64 {
	if s == "" {
		die("bad number")
	}
	var v uint64
	for i := 0; i < len(s); i++ {
		c := s[i]
		if c < '0' || c > '9' || v > (math.MaxUint64-9)/10 {
			die("bad number")
		}
		v = v*10 + uint64(c-'0')
	}
	return v
}

func main() {
	args := os.Args
	isWal := len(args) == 6 && args[1] == "wal"
	if !isWal && !(len(args) == 4 && args[1] == "memory") {
		die("usage: btree memory N ROUNDS | btree wal N ROUNDS DIR GROUP")
	}
	n, rounds := parseU64(args[2]), parseU64(args[3])
	var group uint64
	if isWal {
		group = parseU64(args[5])
	}
	if n < scanLen || n > 10000000 || rounds < 1 {
		die("need 100 <= N <= 10000000 and ROUNDS >= 1")
	}
	mutations := n + (n+1)/2
	var lat [4][]uint64
	for i := range lat {
		lat[i] = make([]uint64, mutations+1)
	}
	mode := "memory"
	if isWal {
		mode = "wal"
	}
	str("{\"mode\":\"" + mode + "\",\"n\":")
	u64(n)
	str(",\"group\":")
	u64(group)
	str(",\"rounds\":[")
	// ROUNDS throughput rounds, then one round that times every operation.
	for r := uint64(0); r <= rounds; r++ {
		if r == rounds {
			str("],\"latency_round\":")
		} else if r != 0 {
			str(",")
		}
		if isWal {
			walRound(n, args[4], group, r == rounds, lat[0], lat[1])
		} else {
			memoryRound(n, r == rounds, lat)
		}
	}
	str("}\n")
	if out.Flush() != nil {
		die("stdout write failed")
	}
}
