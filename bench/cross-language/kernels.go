// Ports of the Are We Fast Yet kernels (see AWFY-LICENSE.md).
package main

const sieveCapacity = 32 * 1024 * 1024
const queenCapacity = 12

// Eleven elements make 823,059,745 calls, the largest count that fits AWFY's int32.
const permuteCapacity = 11

func sieve(flags []bool) int {
	size := len(flags)
	for i := range flags {
		flags[i] = true
	}

	count := 0
	for i := 2; i <= size; i++ {
		if flags[i-1] {
			count++
			for k := i + i; k <= size; k += i {
				flags[k-1] = false
			}
		}
	}
	return count
}

type queenBoard struct {
	freeRows  [queenCapacity]bool
	freeMaxs  [2 * queenCapacity]bool
	freeMins  [2 * queenCapacity]bool
	queenRows [queenCapacity]int32
}

func (b *queenBoard) set(row, max, min int, free bool) {
	b.freeRows[row] = free
	b.freeMaxs[max] = free
	b.freeMins[min] = free
}

func (b *queenBoard) place(column, size int) bool {
	for row := 0; row < size; row++ {
		max, min := column+row, column+size-1-row
		if b.freeRows[row] && b.freeMaxs[max] && b.freeMins[min] {
			b.queenRows[row] = int32(column)
			b.set(row, max, min, false)
			if column+1 == size || b.place(column+1, size) {
				return true
			}
			b.set(row, max, min, true)
		}
	}
	return false
}

func solveQueens(size int) bool {
	var board queenBoard
	for i := range board.freeRows {
		board.freeRows[i] = true
		board.queenRows[i] = -1
	}
	for i := range board.freeMaxs {
		board.freeMaxs[i], board.freeMins[i] = true, true
	}
	if !board.place(0, size) {
		return false
	}
	sum := int32(0)
	for _, column := range board.queenRows[:size] {
		if column < 0 {
			return false
		}
		sum += column
	}
	return sum == int32(size*(size-1)/2)
}

func queens(size int) int {
	for range 10 {
		if !solveQueens(size) {
			return 0
		}
	}
	return 1
}

func mandelbrot(size int) int {
	sum := 0
	for y := 0; y < size; y++ {
		ci := 2.0*float64(y)/float64(size) - 1.0
		var acc byte
		bits := 0
		for x := 0; x < size; x++ {
			cr := 2.0*float64(x)/float64(size) - 1.5
			zrzr, zi, zizi := 0.0, 0.0, 0.0
			var escape byte
			for range 50 {
				zr := zrzr - zizi + cr
				// Explicit rounding keeps Go from fusing the multiply and add.
				zi = float64(2.0*zr*zi) + ci
				zrzr, zizi = zr*zr, zi*zi
				if float64(zrzr)+float64(zizi) > 4.0 {
					escape = 1
					break
				}
			}
			acc = (acc << 1) + escape
			bits++
			if bits == 8 || x == size-1 {
				sum += int(acc << (8 - bits))
				acc, bits = 0, 0
			}
		}
	}
	return sum
}

type permuter struct {
	count int32
	v     [permuteCapacity]int32
}

func (p *permuter) swap(i, j int) {
	tmp := p.v[i]
	p.v[i] = p.v[j]
	p.v[j] = tmp
}

func (p *permuter) permute(n int) {
	p.count++
	if n != 0 {
		n1 := n - 1
		p.permute(n1)
		for i := n1; i >= 0; i-- {
			p.swap(n1, i)
			p.permute(n1)
			p.swap(n1, i)
		}
	}
}

func permute(size int) int {
	var p permuter
	// Distinct elements make every swap move data; AWFY's zero-filled array cannot show one.
	for i := range p.v[:size] {
		p.v[i] = int32(i)
	}
	p.permute(size)
	// Every swap is undone after its recursive call, so the array must be restored.
	for i, value := range p.v[:size] {
		if value != int32(i) {
			return 0
		}
	}
	return int(p.count)
}
