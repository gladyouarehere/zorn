package main

import (
	"bufio"
	"encoding/json"
	"fmt"
	"os"
	"strconv"
	"time"
)

type Instruction struct{ op, arg int64 }
type Node struct{ op, value int64 }
type VMResult struct {
	Registers [8]int64   `json:"registers"`
	Memory    [128]int64 `json:"memory"`
	Steps     uint64     `json:"steps"`
}
type Sample struct {
	VM     VMResult `json:"vm"`
	AST    int64    `json:"ast"`
	Visits uint64   `json:"ast_visits"`
	VMNS   int64    `json:"vm_ns"`
	ASTNS  int64    `json:"ast_ns"`
}

func run(code []Instruction) VMResult {
	var stack [1024]int64
	var locals [512]int64
	var result VMResult
	var returns [64]int
	sp, depth, pc := 0, 0, 0
	push := func(x int64) { stack[sp] = x; sp++ }
	pop := func() int64 { sp--; return stack[sp] }
	for {
		ins := code[pc]
		pc++
		result.Steps++
		if result.Steps > 10000000 {
			panic("guest instruction limit")
		}
		switch ins.op {
		case 0:
			if sp != 0 || depth != 0 {
				panic("unbalanced stack")
			}
			copy(result.Registers[:], locals[:8])
			return result
		case 1:
			push(ins.arg)
		case 2:
			_ = pop()
		case 3:
			push(stack[sp-1])
		case 4:
			y := pop()
			x := pop()
			push(y)
			push(x)
		case 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 25, 26, 27, 28, 29:
			y := pop()
			x := pop()
			var v int64
			switch ins.op {
			case 5:
				v = x + y
			case 6:
				v = x - y
			case 7:
				v = x * y
			case 8:
				v = x / y
			case 9:
				v = x % y
			case 10:
				if x == y {
					v = 1
				}
			case 11:
				if x != y {
					v = 1
				}
			case 12:
				if x < y {
					v = 1
				}
			case 13:
				if x <= y {
					v = 1
				}
			case 14:
				if x > y {
					v = 1
				}
			case 15:
				if x >= y {
					v = 1
				}
			case 25:
				v = x & y
			case 26:
				v = x | y
			case 27:
				v = x ^ y
			case 28:
				v = x << y
			case 29:
				v = x >> y
			}
			push(v)
		case 16:
			pc = int(ins.arg)
		case 17:
			if pop() == 0 {
				pc = int(ins.arg)
			}
		case 18:
			if pop() != 0 {
				pc = int(ins.arg)
			}
		case 19:
			push(locals[depth*8+int(ins.arg)])
		case 20:
			locals[depth*8+int(ins.arg)] = pop()
		case 21:
			x := pop()
			returns[depth] = pc
			depth++
			for i := 0; i < 8; i++ {
				locals[depth*8+i] = 0
			}
			locals[depth*8] = x
			pc = int(ins.arg)
		case 22:
			depth--
			pc = returns[depth]
		case 23:
			i := pop()
			push(result.Memory[i])
		case 24:
			x := pop()
			i := pop()
			result.Memory[i] = x
		case 30:
			push(-pop())
		case 31:
		default:
			panic("invalid opcode")
		}
	}
}
func evaluate(tree *[511]Node, index int, visits *uint64) int64 {
	*visits++
	node := tree[index]
	if node.op == 0 {
		return node.value
	}
	a := evaluate(tree, 2*index+1, visits)
	b := evaluate(tree, 2*index+2, visits)
	if node.op == 1 {
		return a + b
	}
	if node.op == 2 {
		return a - b
	}
	return a * b
}
func main() {
	if len(os.Args) != 4 {
		panic("usage: main PROGRAM WARMUP SAMPLES")
	}
	f, err := os.Open(os.Args[1])
	if err != nil {
		panic(err)
	}
	defer f.Close()
	r := bufio.NewReader(f)
	var n int
	if _, err = fmt.Fscan(r, &n); err != nil || n < 1 || n > 512 {
		panic("bad fixture")
	}
	code := make([]Instruction, n)
	for i := range code {
		if _, err = fmt.Fscan(r, &code[i].op, &code[i].arg); err != nil || code[i].op < 0 || code[i].op >= 32 {
			panic("bad instruction")
		}
	}
	warmup, err := strconv.Atoi(os.Args[2])
	if err != nil || warmup < 0 {
		panic("bad warmup")
	}
	count, err := strconv.Atoi(os.Args[3])
	if err != nil || count < 1 {
		panic("bad sample count")
	}
	var tree [511]Node
	for i := range tree {
		if i >= 255 {
			tree[i] = Node{0, int64(i%7 + 1)}
		} else if i >= 127 && i%3 == 2 {
			tree[i] = Node{3, int64(i)}
		} else if i%2 == 0 {
			tree[i] = Node{1, int64(i)}
		} else {
			tree[i] = Node{2, int64(i)}
		}
	}
	samples := make([]Sample, warmup+count)
	for i := range samples {
		s := &samples[i]
		start := time.Now()
		s.VM = run(code)
		s.VMNS = time.Since(start).Nanoseconds()
		start = time.Now()
		s.AST = evaluate(&tree, 0, &s.Visits)
		s.ASTNS = time.Since(start).Nanoseconds()
	}
	if err = json.NewEncoder(os.Stdout).Encode(samples); err != nil {
		panic(err)
	}
}
