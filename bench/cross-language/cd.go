// CD collision detector derived from Are We Fast Yet? (see AWFY-LICENSE.md).
// One generic pointer-based red-black tree serves every map, as upstream.
// Explicit float64 conversions round products so no multiply-add is fused.
package main

import (
	"encoding/json"
	"math"
	"os"
	"strconv"
	"time"
)

const (
	minX, minY, maxX, maxY, minZ, maxZ = 0.0, 0.0, 1000.0, 1000.0, 0.0, 10.0
	proximityRadius                    = 1.0
	goodVoxelSize                      = proximityRadius * 2.0
)

type keyer[K any] interface{ compareTo(K) int }

type color bool

const (
	red   color = false
	black color = true
)

type node[K, V any] struct {
	key                 K
	value               V
	left, right, parent *node[K, V]
	color               color
}

type redBlackTree[K keyer[K], V any] struct{ root *node[K, V] }

func treeMinimum[K, V any](x *node[K, V]) *node[K, V] {
	current := x
	for current.left != nil {
		current = current.left
	}
	return current
}

func (x *node[K, V]) successor() *node[K, V] {
	if x.right != nil {
		return treeMinimum(x.right)
	}
	y := x.parent
	for y != nil && x == y.right {
		x = y
		y = y.parent
	}
	return y
}

type insertResult[K, V any] struct {
	isNewEntry bool
	newNode    *node[K, V]
	oldValue   V
}

func (t *redBlackTree[K, V]) treeInsert(key K, value V) insertResult[K, V] {
	var y *node[K, V]
	x := t.root
	for x != nil {
		y = x
		c := key.compareTo(x.key)
		if c < 0 {
			x = x.left
		} else if c > 0 {
			x = x.right
		} else {
			old := x.value
			x.value = value
			return insertResult[K, V]{false, nil, old}
		}
	}
	z := &node[K, V]{key: key, value: value, parent: y, color: red}
	if y == nil {
		t.root = z
	} else if key.compareTo(y.key) < 0 {
		y.left = z
	} else {
		y.right = z
	}
	var zero V
	return insertResult[K, V]{true, z, zero}
}

func (t *redBlackTree[K, V]) leftRotate(x *node[K, V]) *node[K, V] {
	y := x.right
	x.right = y.left
	if y.left != nil {
		y.left.parent = x
	}
	y.parent = x.parent
	if x.parent == nil {
		t.root = y
	} else if x == x.parent.left {
		x.parent.left = y
	} else {
		x.parent.right = y
	}
	y.left = x
	x.parent = y
	return y
}

func (t *redBlackTree[K, V]) rightRotate(y *node[K, V]) *node[K, V] {
	x := y.left
	y.left = x.right
	if x.right != nil {
		x.right.parent = y
	}
	x.parent = y.parent
	if y.parent == nil {
		t.root = x
	} else if y == y.parent.left {
		y.parent.left = x
	} else {
		y.parent.right = x
	}
	x.right = y
	y.parent = x
	return x
}

// put returns the previous value and whether the key already existed.
func (t *redBlackTree[K, V]) put(key K, value V) (V, bool) {
	r := t.treeInsert(key, value)
	if !r.isNewEntry {
		return r.oldValue, true
	}
	x := r.newNode
	for x != t.root && x.parent.color == red {
		if x.parent == x.parent.parent.left {
			y := x.parent.parent.right
			if y != nil && y.color == red {
				x.parent.color = black
				y.color = black
				x.parent.parent.color = red
				x = x.parent.parent
			} else {
				if x == x.parent.right {
					x = x.parent
					t.leftRotate(x)
				}
				x.parent.color = black
				x.parent.parent.color = red
				t.rightRotate(x.parent.parent)
			}
		} else {
			y := x.parent.parent.left
			if y != nil && y.color == red {
				x.parent.color = black
				y.color = black
				x.parent.parent.color = red
				x = x.parent.parent
			} else {
				if x == x.parent.left {
					x = x.parent
					t.rightRotate(x)
				}
				x.parent.color = black
				x.parent.parent.color = red
				t.leftRotate(x.parent.parent)
			}
		}
	}
	t.root.color = black
	var zero V
	return zero, false
}

// remove returns the removed value and whether the key existed.
func (t *redBlackTree[K, V]) remove(key K) (V, bool) {
	z := t.findNode(key)
	if z == nil {
		var zero V
		return zero, false
	}
	var y *node[K, V]
	if z.left == nil || z.right == nil {
		y = z
	} else {
		y = z.successor()
	}
	var x *node[K, V]
	if y.left != nil {
		x = y.left
	} else {
		x = y.right
	}
	var xParent *node[K, V]
	if x != nil {
		x.parent = y.parent
		xParent = x.parent
	} else {
		xParent = y.parent
	}
	if y.parent == nil {
		t.root = x
	} else if y == y.parent.left {
		y.parent.left = x
	} else {
		y.parent.right = x
	}
	if y != z {
		if y.color == black {
			t.removeFixup(x, xParent)
		}
		y.parent = z.parent
		y.color = z.color
		y.left = z.left
		y.right = z.right
		if z.left != nil {
			z.left.parent = y
		}
		if z.right != nil {
			z.right.parent = y
		}
		if z.parent != nil {
			if z.parent.left == z {
				z.parent.left = y
			} else {
				z.parent.right = y
			}
		} else {
			t.root = y
		}
	} else if y.color == black {
		t.removeFixup(x, xParent)
	}
	return z.value, true
}

func (t *redBlackTree[K, V]) removeFixup(x, xParent *node[K, V]) {
	for x != t.root && (x == nil || x.color == black) {
		if x == xParent.left {
			w := xParent.right
			if w.color == red {
				w.color = black
				xParent.color = red
				t.leftRotate(xParent)
				w = xParent.right
			}
			if (w.left == nil || w.left.color == black) &&
				(w.right == nil || w.right.color == black) {
				w.color = red
				x = xParent
				xParent = x.parent
			} else {
				if w.right == nil || w.right.color == black {
					w.left.color = black
					w.color = red
					t.rightRotate(w)
					w = xParent.right
				}
				w.color = xParent.color
				xParent.color = black
				if w.right != nil {
					w.right.color = black
				}
				t.leftRotate(xParent)
				x = t.root
				xParent = x.parent
			}
		} else {
			w := xParent.left
			if w.color == red {
				w.color = black
				xParent.color = red
				t.rightRotate(xParent)
				w = xParent.left
			}
			if (w.right == nil || w.right.color == black) &&
				(w.left == nil || w.left.color == black) {
				w.color = red
				x = xParent
				xParent = x.parent
			} else {
				if w.left == nil || w.left.color == black {
					w.right.color = black
					w.color = red
					t.leftRotate(w)
					w = xParent.left
				}
				w.color = xParent.color
				xParent.color = black
				if w.left != nil {
					w.left.color = black
				}
				t.rightRotate(xParent)
				x = t.root
				xParent = x.parent
			}
		}
	}
	if x != nil {
		x.color = black
	}
}

// get returns a pointer to the stored value, or nil.
func (t *redBlackTree[K, V]) get(key K) *V {
	n := t.findNode(key)
	if n == nil {
		return nil
	}
	return &n.value
}

func (t *redBlackTree[K, V]) findNode(key K) *node[K, V] {
	current := t.root
	for current != nil {
		c := key.compareTo(current.key)
		if c == 0 {
			return current
		}
		if c < 0 {
			current = current.left
		} else {
			current = current.right
		}
	}
	return nil
}

func (t *redBlackTree[K, V]) forEach(fn func(K, V)) {
	if t.root == nil {
		return
	}
	for current := treeMinimum(t.root); current != nil; current = current.successor() {
		fn(current.key, current.value)
	}
}

type callSign int

func (c callSign) compareTo(o callSign) int {
	if c == o {
		return 0
	}
	if c < o {
		return -1
	}
	return 1
}

type vector2D struct{ x, y float64 }

func compareNumbers(a, b float64) int {
	if a == b {
		return 0
	}
	if a < b {
		return -1
	}
	if a > b {
		return 1
	}
	// NaN is smaller than non-NaN.
	if a == a {
		return 1
	}
	return -1
}

func (v vector2D) plus(o vector2D) vector2D  { return vector2D{v.x + o.x, v.y + o.y} }
func (v vector2D) minus(o vector2D) vector2D { return vector2D{v.x - o.x, v.y - o.y} }
func (v vector2D) compareTo(o vector2D) int {
	if r := compareNumbers(v.x, o.x); r != 0 {
		return r
	}
	return compareNumbers(v.y, o.y)
}

type vector3D struct{ x, y, z float64 }

func (v vector3D) plus(o vector3D) vector3D  { return vector3D{v.x + o.x, v.y + o.y, v.z + o.z} }
func (v vector3D) minus(o vector3D) vector3D { return vector3D{v.x - o.x, v.y - o.y, v.z - o.z} }
func (v vector3D) dot(o vector3D) float64 {
	return float64(v.x*o.x) + float64(v.y*o.y) + float64(v.z*o.z)
}
func (v vector3D) squaredMagnitude() float64 { return v.dot(v) }
func (v vector3D) magnitude() float64        { return math.Sqrt(v.squaredMagnitude()) }
func (v vector3D) times(a float64) vector3D {
	return vector3D{float64(v.x * a), float64(v.y * a), float64(v.z * a)}
}

type collision struct {
	aircraftA, aircraftB callSign
	position             vector3D
}

type motion struct {
	callsign       callSign
	posOne, posTwo vector3D
}

func (m *motion) delta() vector3D { return m.posTwo.minus(m.posOne) }

func (m *motion) findIntersection(other *motion) (vector3D, bool) {
	init1, init2 := m.posOne, other.posOne
	vec1, vec2 := m.delta(), other.delta()
	const radius = proximityRadius

	a := vec2.minus(vec1).squaredMagnitude()
	if a != 0.0 {
		b := 2.0 * init1.minus(init2).dot(vec1.minus(vec2))
		c := float64(-radius*radius) + init2.minus(init1).squaredMagnitude()
		discr := float64(b*b) - float64(4.0*a*c)
		if discr < 0.0 {
			return vector3D{}, false
		}
		v1 := (-b - math.Sqrt(discr)) / (2.0 * a)
		v2 := (-b + math.Sqrt(discr)) / (2.0 * a)
		if v1 <= v2 && ((v1 <= 1.0 && 1.0 <= v2) || (v1 <= 0.0 && 0.0 <= v2) ||
			(0.0 <= v1 && v2 <= 1.0)) {
			v := 0.0
			if v1 <= 0.0 {
				v = 0.0
			} else {
				v = v1
			}
			result1 := init1.plus(vec1.times(v))
			result2 := init2.plus(vec2.times(v))
			result := result1.plus(result2).times(0.5)
			if result.x >= minX && result.x <= maxX &&
				result.y >= minY && result.y <= maxY &&
				result.z >= minZ && result.z <= maxZ {
				return result, true
			}
		}
		return vector3D{}, false
	}
	dist := init2.minus(init1).magnitude()
	if dist <= radius {
		return init1.plus(init2).times(0.5), true
	}
	return vector3D{}, false
}

type aircraft struct {
	callsign callSign
	position vector3D
}

type voxelMap = redBlackTree[vector2D, *[]motion]

var (
	horizontal = vector2D{goodVoxelSize, 0.0}
	vertical   = vector2D{0.0, goodVoxelSize}
)

type collisionDetector struct {
	state redBlackTree[callSign, vector3D]
}

func isInVoxel(voxel vector2D, m *motion) bool {
	if voxel.x > maxX || voxel.x < minX || voxel.y > maxY || voxel.y < minY {
		return false
	}
	init, fin := m.posOne, m.posTwo
	const vS = goodVoxelSize
	const r = proximityRadius / 2.0

	vX, x0, xv := voxel.x, init.x, fin.x-init.x
	vY, y0, yv := voxel.y, init.y, fin.y-init.y

	lowX := (vX - r - x0) / xv
	highX := (vX + vS + r - x0) / xv
	if xv < 0.0 {
		lowX, highX = highX, lowX
	}
	lowY := (vY - r - y0) / yv
	highY := (vY + vS + r - y0) / yv
	if yv < 0.0 {
		lowY, highY = highY, lowY
	}

	return ((xv == 0.0 && vX <= x0+r && x0-r <= vX+vS) || // no motion in x
		(lowX <= 1.0 && 1.0 <= highX) || (lowX <= 0.0 && 0.0 <= highX) ||
		(0.0 <= lowX && highX <= 1.0)) &&
		((yv == 0.0 && vY <= y0+r && y0-r <= vY+vS) || // no motion in y
			((lowY <= 1.0 && 1.0 <= highY) || (lowY <= 0.0 && 0.0 <= highY) ||
				(0.0 <= lowY && highY <= 1.0))) &&
		(xv == 0.0 || yv == 0.0 || // no motion in x or y or both
			(lowY <= highX && highX <= highY) ||
			(lowY <= lowX && lowX <= highY) ||
			(lowX <= lowY && highY <= highX))
}

func putIntoMap(vm *voxelMap, voxel vector2D, m *motion) {
	array := vm.get(voxel)
	if array == nil {
		arr := &[]motion{}
		*arr = append(*arr, *m)
		vm.put(voxel, arr)
	} else {
		**array = append(**array, *m)
	}
}

func recurse(vm *voxelMap, seen *redBlackTree[vector2D, bool], next vector2D, m *motion) {
	if !isInVoxel(next, m) {
		return
	}
	if old, ok := seen.put(next, true); ok && old {
		return
	}
	putIntoMap(vm, next, m)

	recurse(vm, seen, next.minus(horizontal), m)
	recurse(vm, seen, next.plus(horizontal), m)
	recurse(vm, seen, next.minus(vertical), m)
	recurse(vm, seen, next.plus(vertical), m)
	recurse(vm, seen, next.minus(horizontal).minus(vertical), m)
	recurse(vm, seen, next.minus(horizontal).plus(vertical), m)
	recurse(vm, seen, next.plus(horizontal).minus(vertical), m)
	recurse(vm, seen, next.plus(horizontal).plus(vertical), m)
}

func reduceCollisionSet(motions []motion) [][]motion {
	vm := &voxelMap{}
	for i := range motions {
		drawMotionOnVoxelMap(vm, &motions[i])
	}
	result := [][]motion{}
	vm.forEach(func(_ vector2D, v *[]motion) {
		if len(*v) > 1 {
			result = append(result, *v)
		}
	})
	return result
}

func voxelHash(position vector3D) vector2D {
	xDiv := int32(position.x / goodVoxelSize)
	yDiv := int32(position.y / goodVoxelSize)
	x := float64(goodVoxelSize * float64(xDiv))
	y := float64(goodVoxelSize * float64(yDiv))
	if position.x < 0 {
		x -= goodVoxelSize
	}
	if position.y < 0 {
		y -= goodVoxelSize
	}
	return vector2D{x, y}
}

func drawMotionOnVoxelMap(vm *voxelMap, m *motion) {
	seen := &redBlackTree[vector2D, bool]{}
	recurse(vm, seen, voxelHash(m.posOne), m)
}

func (d *collisionDetector) handleNewFrame(frame []aircraft) []collision {
	motions := []motion{}
	seen := &redBlackTree[callSign, bool]{}

	for _, a := range frame {
		oldPosition, existed := d.state.put(a.callsign, a.position)
		newPosition := a.position
		seen.put(a.callsign, true)
		if !existed {
			// Treat newly introduced aircraft as if they were stationary.
			oldPosition = newPosition
		}
		motions = append(motions, motion{a.callsign, oldPosition, newPosition})
	}

	toRemove := []callSign{}
	d.state.forEach(func(k callSign, _ vector3D) {
		if wasSeen := seen.get(k); wasSeen == nil || !*wasSeen {
			toRemove = append(toRemove, k)
		}
	})
	for _, k := range toRemove {
		d.state.remove(k)
	}

	allReduced := reduceCollisionSet(motions)
	collisions := []collision{}
	for _, reduced := range allReduced {
		for i := 0; i < len(reduced); i++ {
			motion1 := &reduced[i]
			for j := i + 1; j < len(reduced); j++ {
				motion2 := &reduced[j]
				if c, ok := motion1.findIntersection(motion2); ok {
					collisions = append(collisions, collision{motion1.callsign, motion2.callsign, c})
				}
			}
		}
	}
	return collisions
}

type simulator struct{ aircraft []callSign }

func newSimulator(numAircraft int) *simulator {
	s := &simulator{}
	for i := 0; i < numAircraft; i++ {
		s.aircraft = append(s.aircraft, callSign(i))
	}
	return s
}

func (s *simulator) simulate(t float64) []aircraft {
	frame := []aircraft{}
	for i := 0; i < len(s.aircraft); i += 2 {
		frame = append(frame, aircraft{s.aircraft[i],
			vector3D{t, float64(math.Cos(t)*2) + float64(float64(i)*3), 10}})
		frame = append(frame, aircraft{s.aircraft[i+1],
			vector3D{t, float64(math.Sin(t)*2) + float64(float64(i)*3), 10}})
	}
	return frame
}

func benchmark(numAircrafts int) int {
	const numFrames = 200
	sim := newSimulator(numAircrafts)
	detector := &collisionDetector{}
	actualCollisions := 0
	for i := 0; i < numFrames; i++ {
		t := float64(i) / 10.0
		collisions := detector.handleNewFrame(sim.simulate(t))
		actualCollisions += len(collisions)
	}
	return actualCollisions
}

func verifyResult(actualCollisions, numAircrafts int) bool {
	switch numAircrafts {
	case 1000, 500:
		return actualCollisions == 14484
	case 250:
		return actualCollisions == 10830
	case 200:
		return actualCollisions == 8655
	case 100:
		return actualCollisions == 4305
	case 10:
		return actualCollisions == 390
	case 2:
		return actualCollisions == 42
	}
	return false
}

func kernel(count int) int {
	result := benchmark(count)
	if !verifyResult(result, count) {
		panic("CD verification failed: " + strconv.Itoa(result))
	}
	return result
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
	var last int
	for i := range times {
		start := time.Now()
		last = kernel(count)
		times[i] = time.Since(start).Nanoseconds()
	}
	if err := json.NewEncoder(os.Stdout).Encode(map[string]any{"result": first, "result_final": last, "ns_per_step": times}); err != nil {
		panic(err)
	}
}
