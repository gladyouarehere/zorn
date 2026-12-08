package main

import (
	"encoding/binary"
	"encoding/json"
	"os"
	"strconv"
	"time"
)

type board struct{ cur, opp, mask uint64 }
type result struct {
	Elapsed uint64    `json:"elapsed_ns"`
	Nodes   uint64    `json:"nodes"`
	Best    int       `json:"best"`
	Scores  [7]int    `json:"scores"`
	Visits  [7]uint32 `json:"visits"`
	Points  [7]uint32 `json:"points"`
}

func move(mask uint64, c int) uint64 {
	shift := uint(c * 7)
	return (mask + (uint64(1) << shift)) & (uint64(63) << shift)
}
func won(b uint64) bool {
	for _, s := range []uint{1, 7, 6, 8} {
		m := b & (b >> s)
		if m&(m>>(2*s)) != 0 {
			return true
		}
	}
	return false
}
func play(b board, bit uint64) board { return board{b.opp, b.cur | bit, b.mask | bit} }
func initial(f int) board {
	positions := [][]int{{3, 2, 3, 2, 4, 1, 4, 1}, {3, 3, 2, 4, 2, 4}}
	b := board{}
	for _, c := range positions[f] {
		b = play(b, move(b.mask, c))
	}
	return b
}
func search(b board, d uint32, alpha, beta int, nodes *uint64) int {
	*nodes++
	if d == 0 {
		return 0
	}
	best := -9999
	for c := 0; c < 7; c++ {
		bit := move(b.mask, c)
		if bit == 0 {
			continue
		}
		var v int
		if won(b.cur | bit) {
			v = 100 + int(d)
		} else {
			v = -search(play(b, bit), d-1, -beta, -alpha, nodes)
		}
		if v > best {
			best = v
		}
		if v > alpha {
			alpha = v
		}
		if alpha >= beta {
			break
		}
	}
	if best == -9999 {
		return 0
	}
	return best
}
func alphabeta(depth uint32, fixture int, out *result) {
	b := initial(fixture)
	out.Nodes = 1
	best := -10000
	for c := 0; c < 7; c++ {
		bit := move(b.mask, c)
		v := -9999
		if bit != 0 {
			if won(b.cur | bit) {
				v = 100 + int(depth)
			} else {
				v = -search(play(b, bit), depth-1, -10000, 10000, &out.Nodes)
			}
		}
		out.Scores[c] = v
		if v > best {
			best = v
			out.Best = c
		}
	}
}

type node struct {
	b                               board
	parent                          int
	child                           [7]int
	visits, points, depth, terminal uint32
}

func next(seed *uint32) uint32 { *seed = *seed*1664525 + 1013904223; return *seed }
func hasMove(mask uint64) bool {
	for c := 0; c < 7; c++ {
		if move(mask, c) != 0 {
			return true
		}
	}
	return false
}
func mcts(iterations uint32, fixture int, out *result) {
	tree := make([]node, 1, iterations+1)
	tree[0].b = initial(fixture)
	seed := uint32(0x12345678)
	for i := uint32(0); i < iterations; i++ {
		idx := 0
		for tree[idx].terminal == 0 {
			expanded := false
			for col := 0; col < 7; col++ {
				n := tree[idx]
				bit := move(n.b.mask, col)
				if bit != 0 && n.child[col] == 0 {
					b := play(n.b, bit)
					var terminal uint32
					if won(n.b.cur | bit) {
						if n.depth%2 != 0 {
							terminal = 1
						} else {
							terminal = 3
						}
					} else if !hasMove(b.mask) {
						terminal = 2
					}
					child := len(tree)
					tree[idx].child[col] = child
					tree = append(tree, node{b: b, parent: idx, depth: n.depth + 1, terminal: terminal})
					idx = child
					expanded = true
					break
				}
			}
			if expanded {
				break
			}
			n := tree[idx]
			var best uint64
			chosen := 0
			for col := 0; col < 7; col++ {
				c := n.child[col]
				if c == 0 {
					continue
				}
				x := tree[c]
				gain := x.points
				if n.depth%2 != 0 {
					gain = 2*x.visits - gain
				}
				v := uint64(gain)*1000000/uint64(x.visits) + uint64(n.visits)*1000000/uint64(x.visits)
				if chosen == 0 || v > best {
					best = v
					chosen = c
				}
			}
			idx = chosen
		}
		var points uint32
		if tree[idx].terminal != 0 {
			points = tree[idx].terminal - 1
		} else {
			b := tree[idx].b
			depth := tree[idx].depth
			for {
				var count uint32
				for c := 0; c < 7; c++ {
					if move(b.mask, c) != 0 {
						count++
					}
				}
				if count == 0 {
					points = 1
					break
				}
				selected := next(&seed) % count
				var bit uint64
				for c := 0; c < 7; c++ {
					bit = move(b.mask, c)
					if bit != 0 {
						if selected == 0 {
							break
						}
						selected--
					}
				}
				if won(b.cur | bit) {
					if depth%2 != 0 {
						points = 0
					} else {
						points = 2
					}
					break
				}
				b = play(b, bit)
				depth++
			}
		}
		for {
			tree[idx].visits++
			tree[idx].points += points
			if idx == 0 {
				break
			}
			idx = tree[idx].parent
		}
	}
	out.Nodes = uint64(len(tree))
	var best uint32
	for c := 0; c < 7; c++ {
		child := tree[0].child[c]
		if child != 0 {
			out.Visits[c] = tree[child].visits
			out.Points[c] = tree[child].points
		}
		if out.Visits[c] > best {
			best = out.Visits[c]
			out.Best = c
		}
	}
}
func life(gens uint32, size int) []uint32 {
	stride := size / 32
	length := stride * size
	a := make([]uint32, length)
	b := make([]uint32, length)
	seed := uint32(0x12345678)
	for i := range a {
		a[i] = next(&seed)
	}
	for gen := uint32(0); gen < gens; gen++ {
		for y := 0; y < size; y++ {
			for x := 0; x < stride; x++ {
				i := y*stride + x
				var above, below uint32
				center := a[i]
				if y > 0 {
					above = a[i-stride]
				}
				if y+1 < size {
					below = a[i+stride]
				}
				m := [8]uint32{above << 1, above, above >> 1, center << 1, center >> 1, below << 1, below, below >> 1}
				if y > 0 && x > 0 {
					m[0] |= a[i-stride-1] >> 31
				}
				if y > 0 && x+1 < stride {
					m[2] |= a[i-stride+1] << 31
				}
				if x > 0 {
					m[3] |= a[i-1] >> 31
				}
				if x+1 < stride {
					m[4] |= a[i+1] << 31
				}
				if y+1 < size && x > 0 {
					m[5] |= a[i+stride-1] >> 31
				}
				if y+1 < size && x+1 < stride {
					m[7] |= a[i+stride+1] << 31
				}
				var ones, twos, fours, eights uint32
				for _, word := range m {
					c1 := ones & word
					ones ^= word
					c2 := twos & c1
					twos ^= c1
					c3 := fours & c2
					fours ^= c2
					eights ^= c3
				}
				b[i] = twos &^ fours &^ eights & (ones | center)
			}
		}
		a, b = b, a
	}
	return a
}
func main() {
	mode, _ := strconv.Atoi(os.Args[1])
	amount, _ := strconv.Atoi(os.Args[2])
	parameter, _ := strconv.Atoi(os.Args[3])
	out := result{}
	start := time.Now()
	var grid []uint32
	if mode == 0 {
		alphabeta(uint32(amount), parameter, &out)
	} else if mode == 1 {
		mcts(uint32(amount), parameter, &out)
	} else {
		grid = life(uint32(amount), parameter)
	}
	out.Elapsed = uint64(time.Since(start).Nanoseconds())
	if mode == 2 {
		bytes := make([]byte, len(grid)*4)
		for i, w := range grid {
			binary.LittleEndian.PutUint32(bytes[i*4:], w)
		}
		if err := os.WriteFile(os.Args[4], bytes, 0600); err != nil {
			panic(err)
		}
	}
	if err := json.NewEncoder(os.Stdout).Encode(out); err != nil {
		panic(err)
	}
}
