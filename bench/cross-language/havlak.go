// Havlak loop recognition, derived from Are We Fast Yet? (see AWFY-LICENSE.md).
// Copyright 2011 Google Inc. Licensed under the Apache License, Version 2.0;
// you may not use this file except in compliance with the License. You may
// obtain a copy at http://www.apache.org/licenses/LICENSE-2.0. Distributed on
// an "AS IS" BASIS, WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND.
// Modified: ported to Go from the pinned AWFY Java sources.
//
// The port transliterates the Java object graph: blocks, loops, union-find
// nodes, edges and dictionary entries are heap objects linked by pointers, and
// the som collections (Vector, Set/IdentitySet, IdentityDictionary) are
// reimplemented with AWFY's growth, hashing and resize rules. Every findLoops
// call uses a fresh HavlakLoopFinder, as upstream does.
//
// Usage: havlak INNER WARMUP SAMPLES
package main

import (
	"encoding/json"
	"fmt"
	"os"
	"runtime"
	"time"
)

// ---- som.Vector -------------------------------------------------------------

// initialSize is som.Constants.INITIAL_SIZE.
const initialSize = 10

// Vector is som.Vector: a growable array with a first index, so removeFirst is
// O(1). A nil storage stands for Java's null array.
type Vector[E any] struct {
	storage  []E
	firstIdx int
	lastIdx  int
}

func newVector[E any]() *Vector[E] { return &Vector[E]{} }

func newVectorSize[E any](size int) *Vector[E] {
	v := &Vector[E]{}
	if size != 0 {
		v.storage = make([]E, size)
	}
	return v
}

func (v *Vector[E]) at(idx int) E {
	if v.storage == nil || idx >= len(v.storage) {
		var zero E
		return zero
	}
	return v.storage[idx]
}

func (v *Vector[E]) atPut(idx int, val E) {
	if v.storage == nil {
		v.storage = make([]E, max(idx+1, initialSize))
	} else if idx >= len(v.storage) {
		newLength := len(v.storage)
		for newLength <= idx {
			newLength *= 2
		}
		grown := make([]E, newLength)
		copy(grown, v.storage)
		v.storage = grown
	}
	v.storage[idx] = val
	if v.lastIdx < idx+1 {
		v.lastIdx = idx + 1
	}
}

func (v *Vector[E]) append(elem E) {
	if v.storage == nil {
		v.storage = make([]E, initialSize)
	} else if v.lastIdx >= len(v.storage) {
		grown := make([]E, 2*len(v.storage))
		copy(grown, v.storage)
		v.storage = grown
	}
	v.storage[v.lastIdx] = elem
	v.lastIdx++
}

func (v *Vector[E]) isEmpty() bool { return v.lastIdx == v.firstIdx }

func (v *Vector[E]) removeFirst() E {
	if v.isEmpty() {
		var zero E
		return zero
	}
	v.firstIdx++
	return v.storage[v.firstIdx-1]
}

func (v *Vector[E]) removeAll() {
	v.firstIdx = 0
	v.lastIdx = 0
	if v.storage != nil {
		v.storage = make([]E, len(v.storage))
	}
}

func (v *Vector[E]) size() int { return v.lastIdx - v.firstIdx }

// ---- som.Set / som.IdentitySet ----------------------------------------------

// Set is som.Set and som.IdentitySet: a vector with a linear contains check
// before append. Go's == is value equality for the int sets (Set<Integer>) and
// identity for the pointer sets (IdentitySet), matching the Java classes.
type Set[E comparable] struct {
	items *Vector[E]
}

func newSet[E comparable]() *Set[E] {
	return &Set[E]{items: newVectorSize[E](initialSize)}
}

func (s *Set[E]) size() int { return s.items.size() }

func (s *Set[E]) contains(obj E) bool {
	items := s.items
	for i := items.firstIdx; i < items.lastIdx; i++ {
		if items.storage[i] == obj {
			return true
		}
	}
	return false
}

func (s *Set[E]) add(obj E) {
	if !s.contains(obj) {
		s.items.append(obj)
	}
}

// ---- som.IdentityDictionary<BasicBlock, Integer> ----------------------------

const dictInitialCapacity = 16

type dictEntry struct {
	hash  int32
	key   *BasicBlock
	value int
	next  *dictEntry
}

func (e *dictEntry) match(hash int32, key *BasicBlock) bool {
	return e.hash == hash && e.key == key
}

// IdentityDictionary is som.IdentityDictionary keyed by *BasicBlock, a chained
// hash map; a nil key hashes to 0.
type IdentityDictionary struct {
	buckets []*dictEntry
	size    int
}

func newIdentityDictionary() *IdentityDictionary {
	return &IdentityDictionary{buckets: make([]*dictEntry, dictInitialCapacity)}
}

// dictHash is Dictionary.hash: customHash() ^ customHash() >>> 16.
func dictHash(key *BasicBlock) int32 {
	if key == nil {
		return 0
	}
	h := uint32(key.name)
	return int32(h ^ (h >> 16))
}

func (d *IdentityDictionary) bucketIdx(hash int32) int {
	return (len(d.buckets) - 1) & int(hash)
}

func (d *IdentityDictionary) at(key *BasicBlock) int {
	hash := dictHash(key)
	for e := d.buckets[d.bucketIdx(hash)]; e != nil; e = e.next {
		if e.match(hash, key) {
			return e.value
		}
	}
	// Java unboxes the null result and throws; this workload never does.
	panic("IdentityDictionary.at: missing key")
}

func (d *IdentityDictionary) atPut(key *BasicBlock, value int) {
	hash := dictHash(key)
	i := d.bucketIdx(hash)
	current := d.buckets[i]
	if current == nil {
		d.buckets[i] = &dictEntry{hash: hash, key: key, value: value}
		d.size++
	} else {
		d.insertBucketEntry(key, value, hash, current)
	}
	if d.size > len(d.buckets) {
		d.resize()
	}
}

func (d *IdentityDictionary) insertBucketEntry(key *BasicBlock, value int, hash int32, head *dictEntry) {
	current := head
	for {
		if current.match(hash, key) {
			current.value = value
			return
		}
		if current.next == nil {
			d.size++
			current.next = &dictEntry{hash: hash, key: key, value: value}
			return
		}
		current = current.next
	}
}

func (d *IdentityDictionary) resize() {
	oldStorage := d.buckets
	d.buckets = make([]*dictEntry, len(oldStorage)*2)
	d.transferEntries(oldStorage)
}

func (d *IdentityDictionary) transferEntries(oldStorage []*dictEntry) {
	for i := 0; i < len(oldStorage); i++ {
		current := oldStorage[i]
		if current != nil {
			oldStorage[i] = nil
			if current.next == nil {
				d.buckets[int(current.hash)&(len(d.buckets)-1)] = current
			} else {
				d.splitBucket(oldStorage, i, current)
			}
		}
	}
}

func (d *IdentityDictionary) splitBucket(oldStorage []*dictEntry, i int, head *dictEntry) {
	var loHead, loTail, hiHead, hiTail *dictEntry
	for current := head; current != nil; current = current.next {
		if int(current.hash)&len(oldStorage) == 0 {
			if loTail == nil {
				loHead = current
			} else {
				loTail.next = current
			}
			loTail = current
		} else {
			if hiTail == nil {
				hiHead = current
			} else {
				hiTail.next = current
			}
			hiTail = current
		}
	}
	if loTail != nil {
		loTail.next = nil
		d.buckets[i] = loHead
	}
	if hiTail != nil {
		hiTail.next = nil
		d.buckets[i+len(oldStorage)] = hiHead
	}
}

func (d *IdentityDictionary) removeAll() {
	d.buckets = make([]*dictEntry, len(d.buckets))
	d.size = 0
}

// ---- BasicBlock, BasicBlockEdge, ControlFlowGraph ---------------------------

type BasicBlock struct {
	inEdges  *Vector[*BasicBlock]
	outEdges *Vector[*BasicBlock]
	name     int32
}

func newBasicBlock(name int) *BasicBlock {
	return &BasicBlock{
		name:     int32(name),
		inEdges:  newVectorSize[*BasicBlock](2),
		outEdges: newVectorSize[*BasicBlock](2),
	}
}

func (b *BasicBlock) numPred() int { return b.inEdges.size() }

type BasicBlockEdge struct {
	from *BasicBlock
	to   *BasicBlock
}

func newBasicBlockEdge(cfg *ControlFlowGraph, fromName, toName int) *BasicBlockEdge {
	e := &BasicBlockEdge{}
	e.from = cfg.createNode(fromName)
	e.to = cfg.createNode(toName)
	e.from.outEdges.append(e.to)
	e.to.inEdges.append(e.from)
	cfg.edgeList.append(e)
	return e
}

type ControlFlowGraph struct {
	basicBlockMap *Vector[*BasicBlock]
	startNode     *BasicBlock
	edgeList      *Vector[*BasicBlockEdge]
}

func newControlFlowGraph() *ControlFlowGraph {
	return &ControlFlowGraph{
		basicBlockMap: newVector[*BasicBlock](),
		edgeList:      newVector[*BasicBlockEdge](),
	}
}

func (c *ControlFlowGraph) createNode(name int) *BasicBlock {
	var node *BasicBlock
	if c.basicBlockMap.at(name) != nil {
		node = c.basicBlockMap.at(name)
	} else {
		node = newBasicBlock(name)
		c.basicBlockMap.atPut(name, node)
	}
	if c.numNodes() == 1 {
		c.startNode = node
	}
	return node
}

func (c *ControlFlowGraph) numNodes() int { return c.basicBlockMap.size() }

// ---- SimpleLoop, LoopStructureGraph -----------------------------------------

type SimpleLoop struct {
	basicBlocks  *Set[*BasicBlock]
	children     *Set[*SimpleLoop]
	parent       *SimpleLoop
	header       *BasicBlock
	isReducible  bool
	isRoot       bool
	nestingLevel int
	counter      int
	depthLevel   int
}

func newSimpleLoop(bb *BasicBlock, isReducible bool) *SimpleLoop {
	l := &SimpleLoop{
		isReducible: isReducible,
		basicBlocks: newSet[*BasicBlock](),
		children:    newSet[*SimpleLoop](),
	}
	if bb != nil {
		l.basicBlocks.add(bb)
	}
	l.header = bb
	return l
}

func (l *SimpleLoop) addNode(bb *BasicBlock) { l.basicBlocks.add(bb) }

func (l *SimpleLoop) setParent(parent *SimpleLoop) {
	l.parent = parent
	l.parent.children.add(l)
}

func (l *SimpleLoop) setNestingLevel(level int) {
	l.nestingLevel = level
	if level == 0 {
		l.isRoot = true
	}
}

type LoopStructureGraph struct {
	root        *SimpleLoop
	loops       *Vector[*SimpleLoop]
	loopCounter int
}

func newLoopStructureGraph() *LoopStructureGraph {
	g := &LoopStructureGraph{loops: newVector[*SimpleLoop]()}
	g.root = newSimpleLoop(nil, true)
	g.root.setNestingLevel(0)
	g.root.counter = g.loopCounter
	g.loopCounter++
	g.loops.append(g.root)
	return g
}

func (g *LoopStructureGraph) createNewLoop(bb *BasicBlock, isReducible bool) *SimpleLoop {
	loop := newSimpleLoop(bb, isReducible)
	loop.counter = g.loopCounter
	g.loopCounter++
	g.loops.append(loop)
	return loop
}

func (g *LoopStructureGraph) calculateNestingLevel() {
	// Link up all first-level loops to the artificial root node.
	loops := g.loops
	for i := loops.firstIdx; i < loops.lastIdx; i++ {
		liter := loops.storage[i]
		if !liter.isRoot && liter.parent == nil {
			liter.setParent(g.root)
		}
	}
	g.calculateNestingLevelRec(g.root, 0)
}

func (g *LoopStructureGraph) calculateNestingLevelRec(loop *SimpleLoop, depth int) {
	loop.depthLevel = depth
	children := loop.children.items
	for i := children.firstIdx; i < children.lastIdx; i++ {
		liter := children.storage[i]
		g.calculateNestingLevelRec(liter, depth+1)
		loop.setNestingLevel(max(loop.nestingLevel, 1+liter.nestingLevel))
	}
}

func (g *LoopStructureGraph) numLoops() int { return g.loops.size() }

// ---- UnionFindNode ----------------------------------------------------------

type UnionFindNode struct {
	parent    *UnionFindNode
	bb        *BasicBlock
	loop      *SimpleLoop
	dfsNumber int
}

func (u *UnionFindNode) initNode(bb *BasicBlock, dfsNumber int) {
	u.parent = u
	u.bb = bb
	u.dfsNumber = dfsNumber
	u.loop = nil
}

// findSet keeps AWFY's path compression: every collected node's parent becomes
// this node's parent field (Java iter.union(parent)), not the root.
func (u *UnionFindNode) findSet() *UnionFindNode {
	nodeList := newVector[*UnionFindNode]()
	node := u
	for node != node.parent {
		if node.parent != node.parent.parent {
			nodeList.append(node)
		}
		node = node.parent
	}
	for i := nodeList.firstIdx; i < nodeList.lastIdx; i++ {
		nodeList.storage[i].union(u.parent)
	}
	return node
}

func (u *UnionFindNode) union(basicBlock *UnionFindNode) { u.parent = basicBlock }

// ---- HavlakLoopFinder -------------------------------------------------------

type basicBlockClass int

const (
	bbTop basicBlockClass = iota
	bbNonHeader
	bbReducible
	bbSelf
	bbIrreducible
	bbDead
	bbLast
)

const (
	unvisited       = 2147483647 // Java Integer.MAX_VALUE
	maxNonBackPreds = 32 * 1024
)

type HavlakLoopFinder struct {
	cfg          *ControlFlowGraph
	lsg          *LoopStructureGraph
	nonBackPreds *Vector[*Set[int]]
	backPreds    *Vector[*Vector[int]]
	number       *IdentityDictionary
	maxSize      int
	header       []int
	typ          []basicBlockClass
	last         []int
	nodes        []*UnionFindNode
}

func newHavlakLoopFinder(cfg *ControlFlowGraph, lsg *LoopStructureGraph) *HavlakLoopFinder {
	return &HavlakLoopFinder{
		cfg:          cfg,
		lsg:          lsg,
		nonBackPreds: newVector[*Set[int]](),
		backPreds:    newVector[*Vector[int]](),
		number:       newIdentityDictionary(),
	}
}

func (f *HavlakLoopFinder) isAncestor(w, v int) bool {
	return w <= v && v <= f.last[w]
}

func (f *HavlakLoopFinder) doDFS(currentNode *BasicBlock, current int) int {
	f.nodes[current].initNode(currentNode, current)
	f.number.atPut(currentNode, current)

	lastID := current
	outerBlocks := currentNode.outEdges
	for i := 0; i < outerBlocks.size(); i++ {
		target := outerBlocks.at(i)
		if f.number.at(target) == unvisited {
			lastID = f.doDFS(target, lastID+1)
		}
	}
	f.last[current] = lastID
	return lastID
}

func (f *HavlakLoopFinder) initAllNodes() {
	blocks := f.cfg.basicBlockMap
	for i := blocks.firstIdx; i < blocks.lastIdx; i++ {
		f.number.atPut(blocks.storage[i], unvisited)
	}
	f.doDFS(f.cfg.startNode, 0)
}

func (f *HavlakLoopFinder) identifyEdges(size int) {
	for w := 0; w < size; w++ {
		f.header[w] = 0
		f.typ[w] = bbNonHeader
		nodeW := f.nodes[w].bb
		if nodeW == nil {
			f.typ[w] = bbDead
		} else {
			f.processEdges(nodeW, w)
		}
	}
}

func (f *HavlakLoopFinder) processEdges(nodeW *BasicBlock, w int) {
	if nodeW.numPred() > 0 {
		inEdges := nodeW.inEdges
		for i := inEdges.firstIdx; i < inEdges.lastIdx; i++ {
			v := f.number.at(inEdges.storage[i])
			if v != unvisited {
				if f.isAncestor(w, v) {
					f.backPreds.at(w).append(v)
				} else {
					f.nonBackPreds.at(w).add(v)
				}
			}
		}
	}
}

func (f *HavlakLoopFinder) findLoops() {
	if f.cfg.startNode == nil {
		return
	}
	size := f.cfg.numNodes()

	f.nonBackPreds.removeAll()
	f.backPreds.removeAll()
	f.number.removeAll()
	if size > f.maxSize {
		f.header = make([]int, size)
		f.typ = make([]basicBlockClass, size)
		f.last = make([]int, size)
		f.nodes = make([]*UnionFindNode, size)
		f.maxSize = size
	}
	for i := 0; i < size; i++ {
		f.nonBackPreds.append(newSet[int]())
		f.backPreds.append(newVector[int]())
		f.nodes[i] = &UnionFindNode{}
	}

	f.initAllNodes()
	f.identifyEdges(size)

	// Start node is root of all other loops.
	f.header[0] = 0

	// Step c: visit nodes in reverse DFS preorder, so inner loop headers are
	// processed before the headers of surrounding loops.
	for w := size - 1; w >= 0; w-- {
		// this is 'P' in Havlak's paper
		nodePool := newVector[*UnionFindNode]()
		nodeW := f.nodes[w].bb
		if nodeW == nil {
			continue
		}
		f.stepD(w, nodePool)

		// Copy nodePool to workList.
		workList := newVector[*UnionFindNode]()
		for i := nodePool.firstIdx; i < nodePool.lastIdx; i++ {
			workList.append(nodePool.storage[i])
		}
		if nodePool.size() != 0 {
			f.typ[w] = bbReducible
		}

		for !workList.isEmpty() {
			x := workList.removeFirst()
			// Step e: an entry that avoids w makes it an irreducible loop
			// header. The algorithm has degenerated past the safeguard.
			if f.nonBackPreds.at(x.dfsNumber).size() > maxNonBackPreds {
				return
			}
			f.stepEProcessNonBackPreds(w, nodePool, workList, x)
		}

		// Collapse the SCC into a single node and link in a loop descriptor.
		if nodePool.size() > 0 || f.typ[w] == bbSelf {
			loop := f.lsg.createNewLoop(nodeW, f.typ[w] != bbIrreducible)
			f.setLoopAttributes(w, nodePool, loop)
		}
	}
}

func (f *HavlakLoopFinder) stepEProcessNonBackPreds(w int, nodePool, workList *Vector[*UnionFindNode], x *UnionFindNode) {
	// Vector.forEach rereads the size, so additions during the walk are visited.
	preds := f.nonBackPreds.at(x.dfsNumber).items
	for i := preds.firstIdx; i < preds.lastIdx; i++ {
		y := f.nodes[preds.storage[i]]
		ydash := y.findSet()
		if !f.isAncestor(w, ydash.dfsNumber) {
			f.typ[w] = bbIrreducible
			f.nonBackPreds.at(w).add(ydash.dfsNumber)
		} else if ydash.dfsNumber != w {
			if !hasNode(nodePool, ydash) {
				workList.append(ydash)
				nodePool.append(ydash)
			}
		}
	}
}

// hasNode is nodePool.hasSome(e -> e == ydash).
func hasNode(pool *Vector[*UnionFindNode], node *UnionFindNode) bool {
	for i := pool.firstIdx; i < pool.lastIdx; i++ {
		if pool.storage[i] == node {
			return true
		}
	}
	return false
}

func (f *HavlakLoopFinder) setLoopAttributes(w int, nodePool *Vector[*UnionFindNode], loop *SimpleLoop) {
	f.nodes[w].loop = loop
	for i := nodePool.firstIdx; i < nodePool.lastIdx; i++ {
		node := nodePool.storage[i]
		f.header[node.dfsNumber] = w
		node.union(f.nodes[w])
		// Nested loops are not added, but linked together.
		if node.loop != nil {
			node.loop.setParent(loop)
		} else {
			loop.addNode(node.bb)
		}
	}
}

func (f *HavlakLoopFinder) stepD(w int, nodePool *Vector[*UnionFindNode]) {
	preds := f.backPreds.at(w)
	for i := preds.firstIdx; i < preds.lastIdx; i++ {
		v := preds.storage[i]
		if v != w {
			nodePool.append(f.nodes[v].findSet())
		} else {
			f.typ[w] = bbSelf
		}
	}
}

// ---- LoopTesterApp ----------------------------------------------------------

type LoopTesterApp struct {
	cfg *ControlFlowGraph
	lsg *LoopStructureGraph
}

func newLoopTesterApp() *LoopTesterApp {
	a := &LoopTesterApp{cfg: newControlFlowGraph(), lsg: newLoopStructureGraph()}
	a.cfg.createNode(0)
	return a
}

// buildDiamond creates four blocks forming an if/then/else diamond.
func (a *LoopTesterApp) buildDiamond(start int) int {
	bb0 := start
	newBasicBlockEdge(a.cfg, bb0, bb0+1)
	newBasicBlockEdge(a.cfg, bb0, bb0+2)
	newBasicBlockEdge(a.cfg, bb0+1, bb0+3)
	newBasicBlockEdge(a.cfg, bb0+2, bb0+3)
	return bb0 + 3
}

func (a *LoopTesterApp) buildConnect(start, end int) {
	newBasicBlockEdge(a.cfg, start, end)
}

func (a *LoopTesterApp) buildStraight(start, n int) int {
	for i := 0; i < n; i++ {
		a.buildConnect(start+i, start+i+1)
	}
	return start + n
}

// buildBaseLoop constructs a simple loop with two diamonds in it.
func (a *LoopTesterApp) buildBaseLoop(from int) int {
	header := a.buildStraight(from, 1)
	diamond1 := a.buildDiamond(header)
	d11 := a.buildStraight(diamond1, 1)
	diamond2 := a.buildDiamond(d11)
	footer := a.buildStraight(diamond2, 1)
	a.buildConnect(diamond2, d11)
	a.buildConnect(diamond1, header)
	a.buildConnect(footer, from)
	footer = a.buildStraight(footer, 1)
	return footer
}

func (a *LoopTesterApp) main(numDummyLoops, findLoopIterations, parLoops, pparLoops, ppparLoops int) (int, int) {
	a.constructSimpleCFG()
	a.addDummyLoops(numDummyLoops)
	a.constructCFG(parLoops, pparLoops, ppparLoops)

	// Performing Loop Recognition, 1 Iteration, then findLoopIteration
	a.findLoops(a.lsg)
	for i := 0; i < findLoopIterations; i++ {
		a.findLoops(newLoopStructureGraph())
	}

	a.lsg.calculateNestingLevel()
	return a.lsg.numLoops(), a.cfg.numNodes()
}

func (a *LoopTesterApp) constructCFG(parLoops, pparLoops, ppparLoops int) {
	n := 2
	for parlooptrees := 0; parlooptrees < parLoops; parlooptrees++ {
		a.cfg.createNode(n + 1)
		a.buildConnect(2, n+1)
		n++
		for i := 0; i < pparLoops; i++ {
			top := n
			n = a.buildStraight(n, 1)
			for j := 0; j < ppparLoops; j++ {
				n = a.buildBaseLoop(n)
			}
			bottom := a.buildStraight(n, 1)
			a.buildConnect(n, top)
			n = bottom
		}
		a.buildConnect(n, 1)
	}
}

func (a *LoopTesterApp) addDummyLoops(numDummyLoops int) {
	for dummyloop := 0; dummyloop < numDummyLoops; dummyloop++ {
		a.findLoops(a.lsg)
	}
}

func (a *LoopTesterApp) findLoops(loopStructure *LoopStructureGraph) {
	finder := newHavlakLoopFinder(a.cfg, loopStructure)
	finder.findLoops()
}

func (a *LoopTesterApp) constructSimpleCFG() {
	a.cfg.createNode(0)
	a.buildBaseLoop(0)
	a.cfg.createNode(1)
	newBasicBlockEdge(a.cfg, 0, 2)
}

// ---- Driver -----------------------------------------------------------------

// oracle is Havlak.verifyResult: INNER -> {loops, nodes}.
var oracle = map[int][2]int{
	15000: {46602, 5213},
	1500:  {6102, 5213},
	150:   {2052, 5213},
	15:    {1647, 5213},
	1:     {1605, 5213},
}

type allocation struct {
	Mallocs         uint64 `json:"mallocs"`
	Frees           uint64 `json:"frees"`
	TotalAllocBytes uint64 `json:"total_alloc_bytes"`
	GCCycles        uint32 `json:"gc_cycles"`
	GCPauseNs       uint64 `json:"gc_pause_ns"`
}

type output struct {
	Result      uint64       `json:"result"`
	ResultFinal uint64       `json:"result_final"`
	NsPerStep   []int64      `json:"ns_per_step"`
	Allocations []allocation `json:"allocations"`
}

func fail(code int, format string, args ...any) {
	fmt.Fprintf(os.Stderr, "havlak: "+format+"\n", args...)
	os.Exit(code)
}

// parseDecimal accepts only a nonempty run of ASCII digits.
func parseDecimal(name, s string) int {
	if s == "" || len(s) > 9 {
		fail(2, "%s must be a decimal integer below 10^9, got %q", name, s)
	}
	n := 0
	for i := 0; i < len(s); i++ {
		c := s[i]
		if c < '0' || c > '9' {
			fail(2, "%s must be a decimal integer, got %q", name, s)
		}
		n = n*10 + int(c-'0')
	}
	return n
}

// invocation is Havlak.innerBenchmarkLoop(inner) without the verification.
func invocation(inner int) (int, int) {
	return newLoopTesterApp().main(inner, 50, 10, 10, 5)
}

func verify(inner, loops, nodes int) uint64 {
	want := oracle[inner]
	if loops != want[0] || nodes != want[1] {
		fail(1, "INNER %d gave loops=%d nodes=%d, expected loops=%d nodes=%d",
			inner, loops, nodes, want[0], want[1])
	}
	return uint64(loops)*4294967296 + uint64(nodes)
}

func main() {
	if len(os.Args) != 4 {
		fail(2, "usage: havlak INNER WARMUP SAMPLES")
	}
	inner := parseDecimal("INNER", os.Args[1])
	warmup := parseDecimal("WARMUP", os.Args[2])
	samples := parseDecimal("SAMPLES", os.Args[3])
	if samples < 1 {
		fail(2, "SAMPLES must be at least 1")
	}
	if _, ok := oracle[inner]; !ok {
		fail(2, "INNER %d has no oracle entry (use 1, 15, 150, 1500 or 15000)", inner)
	}

	var first, last uint64
	haveFirst := false
	record := func(r uint64) {
		if !haveFirst {
			first = r
			haveFirst = true
		}
		last = r
	}

	for i := 0; i < warmup; i++ {
		loops, nodes := invocation(inner)
		record(verify(inner, loops, nodes))
	}

	times := make([]int64, 0, samples)
	allocs := make([]allocation, 0, samples)
	var before, after runtime.MemStats
	for i := 0; i < samples; i++ {
		runtime.ReadMemStats(&before)
		start := time.Now()
		loops, nodes := invocation(inner)
		elapsed := time.Since(start)
		runtime.ReadMemStats(&after)

		record(verify(inner, loops, nodes))
		ns := elapsed.Nanoseconds()
		if ns < 1 {
			ns = 1
		}
		times = append(times, ns)
		allocs = append(allocs, allocation{
			Mallocs:         after.Mallocs - before.Mallocs,
			Frees:           after.Frees - before.Frees,
			TotalAllocBytes: after.TotalAlloc - before.TotalAlloc,
			GCCycles:        after.NumGC - before.NumGC,
			GCPauseNs:       after.PauseTotalNs - before.PauseTotalNs,
		})
	}

	line, err := json.Marshal(output{Result: first, ResultFinal: last, NsPerStep: times, Allocations: allocs})
	if err != nil {
		fail(1, "encoding output: %v", err)
	}
	if _, err := os.Stdout.Write(append(line, '\n')); err != nil {
		fail(1, "writing output: %v", err)
	}
}
