// DeltaBlue incremental constraint solver derived from Are We Fast Yet?
// (see AWFY-LICENSE.md).
package main

import (
	"encoding/json"
	"os"
	"sort"
	"strconv"
	"time"
)

type strength int32

const (
	strengthAbsoluteStrongest strength = -10000
	strengthRequired          strength = -800
	strengthStrongPreferred   strength = -600
	strengthPreferred         strength = -400
	strengthStrongDefault     strength = -200
	strengthDefault           strength = 0
	strengthWeakDefault       strength = 500
	strengthAbsoluteWeakest   strength = 10000
)

func (s strength) stronger(o strength) bool { return s < o }
func (s strength) weaker(o strength) bool   { return s > o }
func (s strength) weakest(o strength) strength {
	if o.weaker(s) {
		return o
	}
	return s
}

type direction int8

const (
	dirNone direction = iota
	dirForward
	dirBackward
)

type constraint interface {
	getStrength() strength
	isInput() bool
	isSatisfied() bool
	addToGraph()
	removeFromGraph()
	chooseMethod(mark int)
	execute()
	markInputs(mark int)
	inputsKnown(mark int) bool
	markUnsatisfied()
	getOutput() *variable
	recalculate()
}

type variable struct {
	value        int
	constraints  []constraint
	determinedBy constraint
	mark         int
	walkStrength strength
	stay         bool
}

func newVariable(val int) *variable {
	return &variable{
		value:        val,
		constraints:  make([]constraint, 0, 2),
		walkStrength: strengthAbsoluteWeakest,
		stay:         true,
	}
}

func (v *variable) addConstraint(c constraint) {
	v.constraints = append(v.constraints, c)
}

func (v *variable) removeConstraint(c constraint) {
	dst := v.constraints[:0]
	for _, existing := range v.constraints {
		if existing != c {
			dst = append(dst, existing)
		}
	}
	v.constraints = dst
	if v.determinedBy == c {
		v.determinedBy = nil
	}
}

func (v *variable) isKnown(mark int) bool {
	return v.mark == mark || v.stay || v.determinedBy == nil
}

type unaryBase struct {
	str       strength
	output    *variable
	satisfied bool
}

func (u *unaryBase) getStrength() strength { return u.str }
func (u *unaryBase) isSatisfied() bool     { return u.satisfied }
func (u *unaryBase) chooseMethod(mark int) {
	u.satisfied = u.output.mark != mark && u.str.stronger(u.output.walkStrength)
}
func (u *unaryBase) markInputs(int)            {}
func (u *unaryBase) inputsKnown(int) bool      { return true }
func (u *unaryBase) markUnsatisfied()          { u.satisfied = false }
func (u *unaryBase) getOutput() *variable      { return u.output }

type stayConstraint struct {
	unaryBase
}

func newStayConstraint(v *variable, s strength, p *planner) *stayConstraint {
	c := &stayConstraint{unaryBase{str: s, output: v}}
	addConstraint(c, p)
	return c
}
func (c *stayConstraint) isInput() bool    { return false }
func (c *stayConstraint) addToGraph()      { c.output.addConstraint(c); c.satisfied = false }
func (c *stayConstraint) removeFromGraph() { c.output.removeConstraint(c); c.satisfied = false }
func (c *stayConstraint) execute()         {}
func (c *stayConstraint) recalculate() {
	c.output.walkStrength = c.str
	c.output.stay = true
	c.execute()
}

type editConstraint struct {
	unaryBase
}

func newEditConstraint(v *variable, s strength, p *planner) *editConstraint {
	c := &editConstraint{unaryBase{str: s, output: v}}
	addConstraint(c, p)
	return c
}
func (c *editConstraint) isInput() bool    { return true }
func (c *editConstraint) addToGraph()      { c.output.addConstraint(c); c.satisfied = false }
func (c *editConstraint) removeFromGraph() { c.output.removeConstraint(c); c.satisfied = false }
func (c *editConstraint) execute()         {}
func (c *editConstraint) recalculate() {
	c.output.walkStrength = c.str
	c.output.stay = false
}

type binaryBase struct {
	str strength
	v1  *variable
	v2  *variable
	dir direction
}

func (b *binaryBase) getStrength() strength { return b.str }
func (b *binaryBase) isInput() bool         { return false }
func (b *binaryBase) isSatisfied() bool     { return b.dir != dirNone }
func (b *binaryBase) markUnsatisfied()      { b.dir = dirNone }
func (b *binaryBase) getOutput() *variable {
	if b.dir == dirForward {
		return b.v2
	}
	return b.v1
}
func (b *binaryBase) inputsKnown(mark int) bool {
	if b.dir == dirForward {
		return b.v1.isKnown(mark)
	}
	return b.v2.isKnown(mark)
}
func (b *binaryBase) chooseMethod(mark int) {
	if b.v1.mark == mark {
		if b.v2.mark != mark && b.str.stronger(b.v2.walkStrength) {
			b.dir = dirForward
			return
		}
		b.dir = dirNone
		return
	}
	if b.v2.mark == mark {
		if b.v1.mark != mark && b.str.stronger(b.v1.walkStrength) {
			b.dir = dirBackward
			return
		}
		b.dir = dirNone
		return
	}
	if b.v1.walkStrength.weaker(b.v2.walkStrength) {
		if b.str.stronger(b.v1.walkStrength) {
			b.dir = dirBackward
			return
		}
		b.dir = dirNone
		return
	}
	if b.str.stronger(b.v2.walkStrength) {
		b.dir = dirForward
		return
	}
	b.dir = dirNone
}

type equalityConstraint struct {
	binaryBase
}

func newEqualityConstraint(v1, v2 *variable, s strength, p *planner) *equalityConstraint {
	c := &equalityConstraint{binaryBase{str: s, v1: v1, v2: v2}}
	addConstraint(c, p)
	return c
}
func (c *equalityConstraint) addToGraph() {
	c.v1.addConstraint(c)
	c.v2.addConstraint(c)
	c.dir = dirNone
}
func (c *equalityConstraint) removeFromGraph() {
	c.v1.removeConstraint(c)
	c.v2.removeConstraint(c)
	c.dir = dirNone
}
func (c *equalityConstraint) markInputs(mark int) {
	if c.dir == dirForward {
		c.v1.mark = mark
	} else {
		c.v2.mark = mark
	}
}
func (c *equalityConstraint) execute() {
	if c.dir == dirForward {
		c.v2.value = c.v1.value
	} else {
		c.v1.value = c.v2.value
	}
}
func (c *equalityConstraint) recalculate() {
	var in, out *variable
	if c.dir == dirForward {
		in, out = c.v1, c.v2
	} else {
		in, out = c.v2, c.v1
	}
	out.walkStrength = c.str.weakest(in.walkStrength)
	out.stay = in.stay
	if out.stay {
		c.execute()
	}
}

type scaleConstraint struct {
	binaryBase
	scale  *variable
	offset *variable
}

func newScaleConstraint(src, scale, offset, dest *variable, s strength, p *planner) *scaleConstraint {
	c := &scaleConstraint{
		binaryBase: binaryBase{str: s, v1: src, v2: dest},
		scale:      scale,
		offset:     offset,
	}
	addConstraint(c, p)
	return c
}
func (c *scaleConstraint) addToGraph() {
	c.v1.addConstraint(c)
	c.v2.addConstraint(c)
	c.scale.addConstraint(c)
	c.offset.addConstraint(c)
	c.dir = dirNone
}
func (c *scaleConstraint) removeFromGraph() {
	c.v1.removeConstraint(c)
	c.v2.removeConstraint(c)
	c.scale.removeConstraint(c)
	c.offset.removeConstraint(c)
	c.dir = dirNone
}
func (c *scaleConstraint) markInputs(mark int) {
	if c.dir == dirForward {
		c.v1.mark = mark
	} else {
		c.v2.mark = mark
	}
	c.scale.mark = mark
	c.offset.mark = mark
}
func (c *scaleConstraint) execute() {
	if c.dir == dirForward {
		c.v2.value = c.v1.value*c.scale.value + c.offset.value
	} else {
		c.v1.value = (c.v2.value - c.offset.value) / c.scale.value
	}
}
func (c *scaleConstraint) recalculate() {
	var in, out *variable
	if c.dir == dirForward {
		in, out = c.v1, c.v2
	} else {
		in, out = c.v2, c.v1
	}
	out.walkStrength = c.str.weakest(in.walkStrength)
	out.stay = in.stay && c.scale.stay && c.offset.stay
	if out.stay {
		c.execute()
	}
}

type planner struct {
	currentMark int
}

func newPlanner() *planner { return &planner{currentMark: 1} }
func (p *planner) newMark() int {
	p.currentMark++
	return p.currentMark
}

func addConstraint(c constraint, p *planner) {
	c.addToGraph()
	p.incrementalAdd(c)
}

func destroyConstraint(c constraint, p *planner) {
	if c.isSatisfied() {
		p.incrementalRemove(c)
	}
	c.removeFromGraph()
}

func satisfy(c constraint, mark int, p *planner) constraint {
	c.chooseMethod(mark)
	if c.isSatisfied() {
		c.markInputs(mark)
		out := c.getOutput()
		overridden := out.determinedBy
		if overridden != nil {
			overridden.markUnsatisfied()
		}
		out.determinedBy = c
		if !p.addPropagate(c, mark) {
			panic("Cycle encountered")
		}
		out.mark = mark
		return overridden
	}
	if c.getStrength() == strengthRequired {
		panic("Could not satisfy a required constraint")
	}
	return nil
}

func (p *planner) incrementalAdd(c constraint) {
	mark := p.newMark()
	overridden := satisfy(c, mark, p)
	for overridden != nil {
		overridden = satisfy(overridden, mark, p)
	}
}

func (p *planner) incrementalRemove(c constraint) {
	out := c.getOutput()
	c.markUnsatisfied()
	c.removeFromGraph()
	unsatisfied := p.removePropagateFrom(out)
	for _, u := range unsatisfied {
		p.incrementalAdd(u)
	}
}

func addConstraintsConsumingTo(v *variable, coll *[]constraint) {
	det := v.determinedBy
	for _, c := range v.constraints {
		if c != det && c.isSatisfied() {
			*coll = append(*coll, c)
		}
	}
}

func (p *planner) addPropagate(c constraint, mark int) bool {
	todo := []constraint{c}
	for head := 0; head < len(todo); head++ {
		d := todo[head]
		out := d.getOutput()
		if out.mark == mark {
			p.incrementalRemove(c)
			return false
		}
		d.recalculate()
		addConstraintsConsumingTo(out, &todo)
	}
	return true
}

func (p *planner) removePropagateFrom(out *variable) []constraint {
	var unsatisfied []constraint
	out.determinedBy = nil
	out.walkStrength = strengthAbsoluteWeakest
	out.stay = true

	todo := []*variable{out}
	for head := 0; head < len(todo); head++ {
		v := todo[head]
		for _, c := range v.constraints {
			if !c.isSatisfied() {
				unsatisfied = append(unsatisfied, c)
			}
		}
		det := v.determinedBy
		for _, c := range v.constraints {
			if c != det && c.isSatisfied() {
				c.recalculate()
				todo = append(todo, c.getOutput())
			}
		}
	}
	sort.Slice(unsatisfied, func(i, j int) bool {
		return unsatisfied[i].getStrength().stronger(unsatisfied[j].getStrength())
	})
	return unsatisfied
}

func (p *planner) makePlan(sources []constraint) []constraint {
	mark := p.newMark()
	plan := make([]constraint, 0, 15)
	todo := sources
	for head := 0; head < len(todo); head++ {
		c := todo[head]
		out := c.getOutput()
		if out.mark != mark && c.inputsKnown(mark) {
			plan = append(plan, c)
			out.mark = mark
			addConstraintsConsumingTo(out, &todo)
		}
	}
	return plan
}

func (p *planner) extractPlanFromConstraints(constraints []constraint) []constraint {
	var sources []constraint
	for _, c := range constraints {
		if c.isInput() && c.isSatisfied() {
			sources = append(sources, c)
		}
	}
	return p.makePlan(sources)
}

func executePlan(plan []constraint) {
	for _, c := range plan {
		c.execute()
	}
}

func (p *planner) change(v *variable, newValue int) {
	editC := newEditConstraint(v, strengthPreferred, p)
	plan := p.extractPlanFromConstraints([]constraint{editC})
	for range 10 {
		v.value = newValue
		executePlan(plan)
	}
	destroyConstraint(editC, p)
}

func chainTest(n int) uint64 {
	p := newPlanner()
	vars := make([]*variable, n+1)
	for i := range vars {
		vars[i] = newVariable(0)
	}
	for i := range n {
		newEqualityConstraint(vars[i], vars[i+1], strengthRequired, p)
	}
	newStayConstraint(vars[n], strengthStrongDefault, p)
	editC := newEditConstraint(vars[0], strengthPreferred, p)
	plan := p.extractPlanFromConstraints([]constraint{editC})
	var sum uint64
	for i := range 100 {
		vars[0].value = i
		executePlan(plan)
		if vars[n].value != i {
			panic("Chain test failed!")
		}
		sum += uint64(vars[n].value)
	}
	planLen := uint64(len(plan))
	destroyConstraint(editC, p)
	return sum + planLen
}

func projectionTest(n int) uint64 {
	p := newPlanner()
	dests := make([]*variable, 0, n)
	scale := newVariable(10)
	offset := newVariable(1000)
	var src, dst *variable
	for i := 1; i <= n; i++ {
		src = newVariable(i)
		dst = newVariable(i)
		dests = append(dests, dst)
		newStayConstraint(src, strengthDefault, p)
		newScaleConstraint(src, scale, offset, dst, strengthRequired, p)
	}

	var sum uint64
	p.change(src, 17)
	if dst.value != 1170 {
		panic("Projection test 1 failed!")
	}
	sum += uint64(dst.value)

	p.change(dst, 1050)
	if src.value != 5 {
		panic("Projection test 2 failed!")
	}
	sum += uint64(src.value)

	p.change(scale, 5)
	for i := 0; i < n-1; i++ {
		if dests[i].value != (i+1)*5+1000 {
			panic("Projection test 3 failed!")
		}
		sum += uint64(dests[i].value)
	}

	p.change(offset, 2000)
	for i := 0; i < n-1; i++ {
		if dests[i].value != (i+1)*5+2000 {
			panic("Projection test 4 failed!")
		}
		sum += uint64(dests[i].value)
	}
	return sum
}

func kernel(n int) uint64 {
	if n <= 0 {
		panic("invalid size")
	}
	chain := chainTest(n)
	proj := projectionTest(n)
	return (chain << 32) | proj
}

func arg(i int, min int) int {
	n, err := strconv.Atoi(os.Args[i])
	if err != nil || n < min {
		panic("invalid argument")
	}
	return n
}

func main() {
	warmup, samples, size := arg(1, 0), arg(2, 1), arg(3, 1)
	first := kernel(size)
	for range warmup {
		kernel(size)
	}
	times := make([]int64, samples)
	var last uint64
	for i := range times {
		start := time.Now()
		last = kernel(size)
		times[i] = time.Since(start).Nanoseconds()
	}
	if err := json.NewEncoder(os.Stdout).Encode(map[string]any{
		"result":       first,
		"result_final": last,
		"ns_per_step":  times,
	}); err != nil {
		panic(err)
	}
}
