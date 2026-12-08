// State-preserving process restart baseline, using the same data and wire format as restart.rs.
package main

import (
	"bufio"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"os"
	"sort"
	"strconv"
	"strings"
)

type node [4]uint64
type state struct {
	size    int
	raw     []byte
	values  []uint64
	arena   []node
	label   string
	lines   []string
	message string
	counts  map[string]uint64
}

var expectedLines = []string{"alpha", "Grüße", "🌍"}
var expectedCounts = map[string]uint64{"alpha": 11, "Grüße": 22, "🌍": 33}

func sizeOK(n int) bool { return n == 1024 || n == 1<<20 || n == 16<<20 || n == 100<<20 }
func newState(n int) (*state, error) {
	if !sizeOK(n) {
		return nil, errors.New("invalid size")
	}
	s := &state{size: n, raw: make([]byte, n/2), values: make([]uint64, n/32), arena: make([]node, n/128),
		label: "owned state ✓", lines: append([]string(nil), expectedLines...), message: "live payload",
		counts: map[string]uint64{"alpha": 11, "Grüße": 22, "🌍": 33}}
	for i := range s.raw {
		s.raw[i] = byte(i)
	}
	for i := range s.values {
		s.values[i] = uint64(i)
	}
	for i := range s.arena {
		s.arena[i] = node{uint64(i), uint64(i), uint64(i), uint64(i)}
	}
	return s, nil
}
func (s *state) validate() error {
	if !sizeOK(s.size) || len(s.raw) != s.size/2 || len(s.values) != s.size/32 || len(s.arena) != s.size/128 ||
		s.label != "owned state ✓" || s.message != "live payload" || len(s.lines) != 3 || len(s.counts) != 3 {
		return errors.New("invalid state shape")
	}
	for i, x := range s.raw {
		if x != byte(i) {
			return errors.New("raw changed")
		}
	}
	for i, x := range s.values {
		if x != uint64(i) {
			return errors.New("sequence changed")
		}
	}
	for i, x := range s.arena {
		if x != (node{uint64(i), uint64(i), uint64(i), uint64(i)}) {
			return errors.New("arena changed")
		}
	}
	for i, x := range expectedLines {
		if s.lines[i] != x {
			return errors.New("lines changed")
		}
	}
	for k, v := range expectedCounts {
		if s.counts[k] != v {
			return errors.New("map changed")
		}
	}
	return nil
}
func write32(w io.Writer, n uint32) error {
	var b [4]byte
	binary.BigEndian.PutUint32(b[:], n)
	_, e := w.Write(b[:])
	return e
}
func write64(w io.Writer, n uint64) error {
	var b [8]byte
	binary.BigEndian.PutUint64(b[:], n)
	_, e := w.Write(b[:])
	return e
}
func read32(r io.Reader) (uint32, error) {
	var b [4]byte
	_, e := io.ReadFull(r, b[:])
	return binary.BigEndian.Uint32(b[:]), e
}
func read64(r io.Reader) (uint64, error) {
	var b [8]byte
	_, e := io.ReadFull(r, b[:])
	return binary.BigEndian.Uint64(b[:]), e
}
func writeString(w io.Writer, s string) error {
	if e := write32(w, uint32(len(s))); e != nil {
		return e
	}
	_, e := io.WriteString(w, s)
	return e
}
func readString(r io.Reader) (string, error) {
	n, e := read32(r)
	if e != nil {
		return "", e
	}
	if n > 1024 {
		return "", errors.New("string too long")
	}
	b := make([]byte, n)
	_, e = io.ReadFull(r, b)
	return string(b), e
}
func (s *state) save(path string) error {
	f, e := os.Create(path)
	if e != nil {
		return e
	}
	defer f.Close()
	w := bufio.NewWriterSize(f, 64*1024)
	if _, e = w.WriteString("ZROWNED1"); e != nil {
		return e
	}
	if e = write64(w, uint64(s.size)); e != nil {
		return e
	}
	if _, e = w.Write(s.raw); e != nil {
		return e
	}
	for _, v := range s.values {
		if e = write64(w, v); e != nil {
			return e
		}
	}
	for _, p := range s.arena {
		for _, v := range p {
			if e = write64(w, v); e != nil {
				return e
			}
		}
	}
	if e = writeString(w, s.label); e != nil {
		return e
	}
	if e = write32(w, uint32(len(s.lines))); e != nil {
		return e
	}
	for _, line := range s.lines {
		if e = writeString(w, line); e != nil {
			return e
		}
	}
	if e = w.WriteByte(1); e != nil {
		return e
	}
	if e = writeString(w, s.message); e != nil {
		return e
	}
	if e = write32(w, uint32(len(s.counts))); e != nil {
		return e
	}
	keys := make([]string, 0, len(s.counts))
	for k := range s.counts {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	for _, k := range keys {
		if e = writeString(w, k); e != nil {
			return e
		}
		if e = write64(w, s.counts[k]); e != nil {
			return e
		}
	}
	return w.Flush()
}
func load(path string) (*state, error) {
	f, e := os.Open(path)
	if e != nil {
		return nil, e
	}
	defer f.Close()
	r := bufio.NewReaderSize(f, 64*1024)
	magic := make([]byte, 8)
	if _, e = io.ReadFull(r, magic); e != nil {
		return nil, e
	}
	if string(magic) != "ZROWNED1" {
		return nil, errors.New("bad magic")
	}
	n, e := read64(r)
	if e != nil {
		return nil, e
	}
	if !sizeOK(int(n)) {
		return nil, errors.New("invalid size")
	}
	s := &state{size: int(n), raw: make([]byte, int(n)/2), values: make([]uint64, int(n)/32), arena: make([]node, int(n)/128)}
	if _, e = io.ReadFull(r, s.raw); e != nil {
		return nil, e
	}
	for i := range s.values {
		s.values[i], e = read64(r)
		if e != nil {
			return nil, e
		}
	}
	for i := range s.arena {
		for j := range s.arena[i] {
			s.arena[i][j], e = read64(r)
			if e != nil {
				return nil, e
			}
		}
	}
	if s.label, e = readString(r); e != nil {
		return nil, e
	}
	count, e := read32(r)
	if e != nil {
		return nil, e
	}
	if count != 3 {
		return nil, errors.New("line count")
	}
	for i := 0; i < 3; i++ {
		v, e := readString(r)
		if e != nil {
			return nil, e
		}
		s.lines = append(s.lines, v)
	}
	tag, e := r.ReadByte()
	if e != nil {
		return nil, e
	}
	if tag != 1 {
		return nil, errors.New("message tag")
	}
	if s.message, e = readString(r); e != nil {
		return nil, e
	}
	count, e = read32(r)
	if e != nil {
		return nil, e
	}
	if count != 3 {
		return nil, errors.New("map count")
	}
	s.counts = make(map[string]uint64)
	for i := 0; i < 3; i++ {
		k, e := readString(r)
		if e != nil {
			return nil, e
		}
		v, e := read64(r)
		if e != nil {
			return nil, e
		}
		s.counts[k] = v
	}
	if _, e = r.ReadByte(); e != io.EOF {
		return nil, errors.New("trailing bytes or read error")
	}
	if e = s.validate(); e != nil {
		return nil, e
	}
	return s, nil
}
func run() error {
	if len(os.Args) != 3 {
		return errors.New("usage: restart-go init SIZE | restore PATH")
	}
	var s *state
	var e error
	switch os.Args[1] {
	case "init":
		n, err := strconv.Atoi(os.Args[2])
		if err != nil {
			return err
		}
		s, e = newState(n)
	case "restore":
		s, e = load(os.Args[2])
	default:
		return errors.New("unknown mode")
	}
	if e != nil {
		return e
	}
	if e = s.validate(); e != nil {
		return e
	}
	fmt.Printf("READY %d\n", s.size)
	line, e := bufio.NewReader(os.Stdin).ReadString('\n')
	if e != nil {
		return e
	}
	path, ok := strings.CutPrefix(strings.TrimSuffix(line, "\n"), "save ")
	if !ok {
		return errors.New("expected save PATH")
	}
	if e = s.save(path); e != nil {
		return e
	}
	fmt.Printf("SAVED %d\n", s.size)
	return nil
}
func main() {
	if e := run(); e != nil {
		fmt.Fprintln(os.Stderr, "restart-go:", e)
		os.Exit(1)
	}
}
