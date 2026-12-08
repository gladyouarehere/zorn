// Thompson NFA simulation, lazily built DFA, and source lexer (README.md),
// ported from kernels.c with the I/O of native.c.
// usage: OP PROGRAM INPUT, where OP is nfa, dfa or lex (lex ignores PROGRAM).
package main

import (
	"bufio"
	"bytes"
	"errors"
	"fmt"
	"os"
	"slices"
	"time"
)

const (
	opMatch = iota
	opRange
	opSplit
	opJmp
)

const dfaLimit = 10000

var errInvalid = errors.New("invalid program or DFA state limit")

type nfa struct {
	n, start   uint32
	op, lo, hi []uint8
	x, y       []uint32
	mark       []uint32 // visited marks of the current closure
	gen        uint32
	stack      []uint32
}

func load(p []byte) (*nfa, error) {
	if len(p) < 8 || string(p[:4]) != "ZRX1" {
		return nil, errInvalid
	}
	m := &nfa{}
	m.n = uint32(p[4]) | uint32(p[5])<<8
	m.start = uint32(p[6]) | uint32(p[7])<<8
	if m.n == 0 || m.start >= m.n || len(p) != 8+int(m.n)*8 {
		return nil, errInvalid
	}
	n := int(m.n)
	b8 := make([]uint8, n*3)
	words := make([]uint32, n*4)
	m.op, m.lo, m.hi = b8[:n], b8[n:2*n], b8[2*n:]
	m.x, m.y, m.mark, m.stack = words[:n], words[n:2*n], words[2*n:3*n], words[3*n:]
	for i := 0; i < n; i++ {
		q := p[8+i*8 : 16+i*8]
		m.op[i] = q[0]
		m.lo[i] = q[1]
		m.hi[i] = q[2]
		m.x[i] = uint32(q[4]) | uint32(q[5])<<8
		m.y[i] = uint32(q[6]) | uint32(q[7])<<8
		m.mark[i] = 0
		if m.op[i] > opJmp || m.x[i] >= m.n || m.y[i] >= m.n {
			return nil, errInvalid
		}
	}
	return m, nil
}

func (m *nfa) nextGen() {
	m.gen++
	if m.gen == 0 {
		clear(m.mark)
		m.gen = 1
	}
}

// add appends the closure of s to list (RANGE and MATCH states only) and
// returns the new length.
func (m *nfa) add(s uint32, list []uint32, length uint32) uint32 {
	// Marking on push keeps every state on the stack at most once.
	top := 0
	if m.mark[s] == m.gen {
		return length
	}
	m.mark[s] = m.gen
	m.stack[top] = s
	top++
	for top > 0 {
		top--
		s = m.stack[top]
		var succ [2]uint32
		count := 0
		switch m.op[s] {
		case opSplit:
			succ[0], succ[1] = m.x[s], m.y[s]
			count = 2
		case opJmp:
			succ[0] = m.x[s]
			count = 1
		default:
			list[length] = s
			length++
		}
		for i := 0; i < count; i++ {
			if t := succ[i]; m.mark[t] != m.gen {
				m.mark[t] = m.gen
				m.stack[top] = t
				top++
			}
		}
	}
	return length
}

// nextLine returns the position after the next '\n' at or after pos, or n.
func nextLine(in []byte, pos int) int {
	if pos < len(in) {
		if i := bytes.IndexByte(in[pos:], '\n'); i >= 0 {
			return pos + i + 1
		}
	}
	return len(in)
}

func rxNFA(prog, in []byte, out *[9]uint64) error {
	m, err := load(prog)
	if err != nil {
		return err
	}
	cur, nxt := make([]uint32, m.n), make([]uint32, m.n)
	var lines, matched, linesum, steps uint64
	n := len(in)
	pos := 0
	for pos < n {
		lines++
		m.nextGen()
		length := m.add(m.start, cur, 0)
		accept := false
		for i := uint32(0); i < length; i++ {
			accept = accept || m.op[cur[i]] == opMatch
		}
		for pos < n && in[pos] != '\n' && !accept {
			c := in[pos]
			pos++
			m.nextGen()
			nextLen := uint32(0)
			for i := uint32(0); i < length; i++ {
				s := cur[i]
				if m.op[s] != opRange {
					continue
				}
				steps++
				if m.lo[s] <= c && c <= m.hi[s] {
					nextLen = m.add(m.x[s], nxt, nextLen)
				}
			}
			nextLen = m.add(m.start, nxt, nextLen)
			for i := uint32(0); i < nextLen; i++ {
				accept = accept || m.op[nxt[i]] == opMatch
			}
			cur, nxt = nxt, cur
			length = nextLen
		}
		if accept {
			matched++
			linesum += lines
		}
		pos = nextLine(in, pos)
	}
	out[0], out[1], out[2], out[3] = lines, matched, linesum, steps
	return nil
}

type dfa struct {
	trans   []int32  // states * 256, -1 = not built yet
	offset  []uint32 // states + 1 offsets into members
	members []uint32
	accept  []bool
	table   []int32 // open addressing, 2 * dfaLimit slots
	count   uint32
	used    uint32
}

// intern sorts the set and returns its state id, or -1 at the limit.
func (d *dfa) intern(m *nfa, set []uint32) int32 {
	slices.Sort(set)
	h := uint32(2166136261)
	for _, s := range set {
		h = (h ^ s) * 16777619
	}
	for slot := h % (2 * dfaLimit); ; slot = (slot + 1) % (2 * dfaLimit) {
		id := d.table[slot]
		if id < 0 {
			if d.count == dfaLimit {
				return -1
			}
			id = int32(d.count)
			d.count++
			d.table[slot] = id
			copy(d.members[d.used:], set)
			d.used += uint32(len(set))
			d.offset[id+1] = d.used
			acc := false
			for _, s := range set {
				acc = acc || m.op[s] == opMatch
			}
			d.accept[id] = acc
			row := d.trans[int(id)*256 : int(id)*256+256]
			for c := range row {
				row[c] = -1
			}
			return id
		}
		a, b := d.offset[id], d.offset[id+1]
		if int(b-a) == len(set) && slices.Equal(d.members[a:b], set) {
			return id
		}
	}
}

func rxDFA(prog, in []byte, out *[9]uint64) error {
	m, err := load(prog)
	if err != nil {
		return err
	}
	set := make([]uint32, m.n)
	d := &dfa{
		trans:   make([]int32, dfaLimit*256),
		offset:  make([]uint32, dfaLimit+1),
		members: make([]uint32, dfaLimit*int(m.n)),
		accept:  make([]bool, dfaLimit),
		table:   make([]int32, 2*dfaLimit),
	}
	for i := range d.table {
		d.table[i] = -1
	}
	m.nextGen()
	initial := d.intern(m, set[:m.add(m.start, set, 0)])
	var lines, matched, linesum uint64
	n := len(in)
	pos := 0
	for pos < n {
		lines++
		s := initial
		for pos < n && in[pos] != '\n' && !d.accept[s] {
			c := in[pos]
			pos++
			t := d.trans[int(s)*256+int(c)]
			if t < 0 {
				m.nextGen()
				length := uint32(0)
				for i := d.offset[s]; i < d.offset[s+1]; i++ {
					q := d.members[i]
					if m.op[q] == opRange && m.lo[q] <= c && c <= m.hi[q] {
						length = m.add(m.x[q], set, length)
					}
				}
				length = m.add(m.start, set, length)
				t = d.intern(m, set[:length])
				if t < 0 {
					return errInvalid
				}
				d.trans[int(s)*256+int(c)] = t
			}
			s = t
		}
		if d.accept[s] {
			matched++
			linesum += lines
		}
		pos = nextLine(in, pos)
	}
	out[0], out[1], out[2], out[3] = lines, matched, linesum, uint64(d.count)
	return nil
}

// --- Lexer ---------------------------------------------------------------

const (
	kIdent = 1 + iota
	kKeyword
	kInt
	kFloat
	kString
	kPunct
	kComment
)

// Byte classes: 1 identifier start, 2 digit, 4 whitespace, 8 single-byte punctuation.
const (
	cAlpha = 1
	cDigit = 2
	cSpace = 4
	cPunct = 8
)

func classes() *[256]uint8 {
	var t [256]uint8
	for c := 'A'; c <= 'Z'; c++ {
		t[c] = cAlpha
		t[c+32] = cAlpha
	}
	t['_'] = cAlpha
	for c := '0'; c <= '9'; c++ {
		t[c] = cDigit
	}
	t[' '], t['\t'], t['\r'], t['\n'] = cSpace, cSpace, cSpace, cSpace
	for _, c := range []byte("{}()[],;:.+-*/%<>=!&|^~?@#") {
		t[c] = cPunct
	}
	return &t
}

// keyword compares the identifier packed little-endian into an integer (all
// keywords are at most 6 bytes).
func keyword(s []byte) bool {
	if len(s) > 6 {
		return false
	}
	var w uint64
	for i := len(s) - 1; i >= 0; i-- {
		w = w*256 + uint64(s[i])
	}
	return w == 28262 || w == 7628140 || w == 7632237 || w == 26217 || w == 1702063205 || w == 435610544247 ||
		w == 7499622 || w == 28265 || w == 121437875889522 || w == 127970521019507 || w == 1819043171 ||
		w == 1702195828 || w == 435728179558 || w == 1819047278 || w == 448345170285 || w == 500186443369
}

// punct2 tests a two-byte operator given as first + 256 * second.
func punct2(pair uint32) bool {
	return pair == 15917 || pair == 15677 || pair == 15649 || pair == 15676 || pair == 15678 || pair == 9766 ||
		pair == 31868 || pair == 11822 || pair == 15659 || pair == 15661 || pair == 15658 || pair == 15663 ||
		pair == 14906 || pair == 15933
}

// lex returns 0 and fills out[0..8], or 1 with the failing offset in out[0].
func lex(in []byte, out *[9]uint64) int {
	t := classes()
	h := uint32(2166136261)
	var tokens uint64
	var counts [8]uint64
	n := len(in)
	pos := 0
	for pos < n {
		c := in[pos]
		cls := t[c]
		start := pos
		var kind int
		if cls == cSpace {
			pos++
			continue
		}
		if c == '/' && pos+1 < n && in[pos+1] == '/' {
			for pos < n && in[pos] != '\n' {
				pos++
			}
			kind = kComment
		} else if cls == cAlpha {
			pos++
			for pos < n && t[in[pos]]&(cAlpha|cDigit) != 0 {
				pos++
			}
			if keyword(in[start:pos]) {
				kind = kKeyword
			} else {
				kind = kIdent
			}
		} else if cls == cDigit {
			kind = kInt
			for pos < n && t[in[pos]] == cDigit {
				pos++
			}
			if pos+1 < n && in[pos] == '.' && t[in[pos+1]] == cDigit {
				pos += 2
				for pos < n && t[in[pos]] == cDigit {
					pos++
				}
				kind = kFloat
			}
			if pos < n && in[pos]|32 == 'e' {
				q := pos + 1
				if q < n && (in[q] == '+' || in[q] == '-') {
					q++
				}
				if q < n && t[in[q]] == cDigit {
					pos = q
					for pos < n && t[in[pos]] == cDigit {
						pos++
					}
					kind = kFloat
				}
			}
			for pos < n && t[in[pos]]&(cAlpha|cDigit) != 0 {
				pos++
			}
		} else if c == '"' {
			pos++
			for {
				if pos >= n || in[pos] == '\n' {
					out[0] = uint64(start)
					return 1
				}
				d := in[pos]
				pos++
				if d == '"' {
					break
				}
				if d == '\\' {
					if pos >= n || in[pos] == '\n' {
						out[0] = uint64(start)
						return 1
					}
					pos++
				}
			}
			kind = kString
		} else {
			if pos+1 < n && punct2(uint32(c)+256*uint32(in[pos+1])) {
				pos += 2
			} else if cls == cPunct {
				pos++
			} else {
				out[0] = uint64(start)
				return 1
			}
			kind = kPunct
		}
		tokens++
		counts[kind]++
		h = (h ^ uint32(kind)) * 16777619
		h = (h ^ uint32(start)) * 16777619
		h = (h ^ uint32(pos-start)) * 16777619
	}
	out[0] = tokens
	out[1] = uint64(h)
	for k := 1; k <= 7; k++ {
		out[k+1] = counts[k]
	}
	return 0
}

func readFile(path string) []byte {
	data, err := os.ReadFile(path)
	if err != nil {
		os.Exit(2)
	}
	return data
}

func main() {
	if len(os.Args) != 4 {
		os.Exit(2)
	}
	op := map[string]int{"nfa": 0, "dfa": 1, "lex": 2}
	mode, ok := op[os.Args[1]]
	if !ok {
		os.Exit(2)
	}
	var prog []byte
	if mode != 2 {
		prog = readFile(os.Args[2])
	}
	input := readFile(os.Args[3])
	var out [9]uint64
	var err error
	rc := 0
	start := time.Now()
	switch mode {
	case 0:
		err = rxNFA(prog, input, &out)
	case 1:
		err = rxDFA(prog, input, &out)
	default:
		rc = lex(input, &out)
	}
	elapsed := time.Since(start).Nanoseconds()
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	w := bufio.NewWriter(os.Stdout)
	switch {
	case mode < 2:
		fmt.Fprintf(w, "%d %d %d %d %d\n", out[0], out[1], out[2], out[3], elapsed)
	case rc != 0:
		fmt.Fprintf(w, "error %d %d\n", out[0], elapsed)
	default:
		fmt.Fprint(w, "ok")
		for _, v := range out {
			fmt.Fprintf(w, " %d", v)
		}
		fmt.Fprintf(w, " %d\n", elapsed)
	}
	if w.Flush() != nil {
		os.Exit(2)
	}
}
