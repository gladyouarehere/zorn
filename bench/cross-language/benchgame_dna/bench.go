package main

import (
	"fmt"
	"io"
	"os"
	"strconv"
)

type node struct{ left, right *node }

func makeTree(depth int) *node {
	if depth == 0 {
		return &node{}
	}
	return &node{makeTree(depth - 1), makeTree(depth - 1)}
}
func check(root *node) uint64 {
	if root.left == nil {
		return 1
	}
	return 1 + check(root.left) + check(root.right)
}
func read(path string) []byte {
	f, err := os.Open(path)
	if err != nil {
		panic(err)
	}
	defer f.Close()
	var data []byte
	block := make([]byte, 65536)
	for {
		n, err := f.Read(block)
		data = append(data, block[:n]...)
		if err != nil {
			if err != io.EOF {
				panic(err)
			}
			break
		}
	}
	return data
}
func fasta(size int, t []byte) []byte {
	n, seed := size/10, uint32(42)
	lengths := []int{2 * n, 3 * n, size - 5*n}
	headers, headerLens := []int{543, 565, 590}, []int{22, 25, 30}
	out := make([]byte, 0, size+size/60+256)
	ip := []float64{.27, .12, .12, .27, .02, .02, .02, .02, .02, .02, .02, .02, .02, .02, .02}
	hp := []float64{.3029549426680, .1979883004921, .1975473066391, .3015094502008}
	iub, homo := make([]float64, 15), make([]float64, 4)
	sum := 0.0
	for i, v := range ip {
		sum += v
		iub[i] = sum
	}
	sum = 0
	for i, v := range hp {
		sum += v
		homo[i] = sum
	}
	for r := 0; r < 3; r++ {
		out = append(out, t[headers[r]:headers[r]+headerLens[r]]...)
		for i := 0; i < lengths[r]; i++ {
			var base byte
			if r == 0 {
				base = t[i%287]
			} else {
				seed = (seed*3877 + 29573) % 139968
				random := float64(seed) / 139968.0
				index := 0
				if r == 1 {
					for index < 14 && random >= iub[index] {
						index++
					}
					base = "acgtBDHKMNRSVWY"[index]
				} else {
					for index < 3 && random >= homo[index] {
						index++
					}
					base = "acgt"[index]
				}
			}
			out = append(out, base)
			if i%60 == 59 {
				out = append(out, '\n')
			}
		}
		if lengths[r]%60 != 0 {
			out = append(out, '\n')
		}
	}
	return out
}
func reverse(in, t []byte) []byte {
	out := make([]byte, 0, len(in)+256)
	pos := 0
	for pos < len(in) {
		if in[pos] != '>' {
			panic("invalid FASTA")
		}
		for pos < len(in) {
			c := in[pos]
			pos++
			out = append(out, c)
			if c == '\n' {
				break
			}
		}
		start := pos
		for pos < len(in) && in[pos] != '>' {
			pos++
		}
		line := 0
		for cursor := pos; cursor > start; {
			cursor--
			c := in[cursor]
			if c != '\n' && c != '\r' {
				other := t[287+int(c)]
				if other == 0 {
					panic("invalid base")
				}
				out = append(out, other)
				line++
				if line == 60 {
					out = append(out, '\n')
					line = 0
				}
			}
		}
		if line != 0 {
			out = append(out, '\n')
		}
	}
	return out
}
func main() {
	if len(os.Args) != 6 {
		panic("usage: op size tables input")
	}
	op, err := strconv.Atoi(os.Args[1])
	if err != nil {
		panic(err)
	}
	n, err := strconv.Atoi(os.Args[2])
	if err != nil || n < 0 {
		panic("invalid size")
	}
	iterations, err := strconv.Atoi(os.Args[5])
	if err != nil || iterations < 1 {
		panic("invalid iterations")
	}
	if op == 0 {
		fmt.Println(check(makeTree(n + 1)))
		retained := makeTree(n)
		fmt.Println(check(retained))
		for i := 0; i < iterations; i++ {
			fmt.Println(check(makeTree(n)))
		}
		fmt.Println(check(retained))
		return
	}
	tables := read(os.Args[3])
	if len(tables) != 620 {
		panic("bad tables")
	}
	var result []byte
	if op == 1 {
		result = fasta(n, tables)
	} else if op == 2 {
		result = reverse(read(os.Args[4]), tables)
	} else {
		panic("invalid operation")
	}
	if _, err = os.Stdout.Write(result); err != nil {
		panic(err)
	}
}
