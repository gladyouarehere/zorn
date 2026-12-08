package main

import (
	"bytes"
	"encoding/json"
	"fmt"
	"os"
	"strconv"
	"time"
	"unicode/utf8"
)

type invalid struct{}

func fail() { panic(invalid{}) }

type reader struct {
	data []byte
	pos  int
}

func (r *reader) take(n int) []byte {
	if n < 0 || n > len(r.data)-r.pos {
		fail()
	}
	p := r.pos
	r.pos += n
	return r.data[p:r.pos]
}
func (r *reader) byte() byte { return r.take(1)[0] }
func (r *reader) be(n int) uint64 {
	var x uint64
	for i := 0; i < n; i++ {
		x = x<<8 | uint64(r.byte())
	}
	return x
}
func (r *reader) expect(s string) {
	if !bytes.Equal(r.take(len(s)), []byte(s)) {
		fail()
	}
}
func (r *reader) varint() uint32 {
	var x uint32
	for i := 0; i < 5; i++ {
		b := r.byte()
		if i == 4 && b > 15 {
			fail()
		}
		x |= uint32(b&127) << uint(7*i)
		if b < 128 {
			if i > 0 && b == 0 {
				fail()
			}
			return x
		}
	}
	fail()
	return 0
}
func (r *reader) done() bool { return r.pos == len(r.data) }

type writer struct{ data []byte }

func (w *writer) byte(b byte)     { w.data = append(w.data, b) }
func (w *writer) put(data []byte) { w.data = append(w.data, data...) }
func (w *writer) str(s string)    { w.data = append(w.data, s...) }
func (w *writer) be(x uint64, n int) {
	for i := n - 1; i >= 0; i-- {
		w.byte(byte(x >> uint(8*i)))
	}
}
func (w *writer) varint(x uint32) {
	for x >= 128 {
		w.byte(byte(x&127) | 128)
		x >>= 7
	}
	w.byte(byte(x))
}

type record struct {
	id     uint32
	text   []byte
	values [3]uint32
}

func rawGet(r *reader) record {
	v := record{id: uint32(r.be(4))}
	n := r.be(4)
	if n > uint64(len(r.data)-r.pos) {
		fail()
	}
	v.text = r.take(int(n))
	if !utf8.Valid(v.text) {
		fail()
	}
	for i := range v.values {
		v.values[i] = uint32(r.be(4))
	}
	return v
}
func rawPut(w *writer, v record) {
	w.be(uint64(v.id), 4)
	w.be(uint64(len(v.text)), 4)
	w.put(v.text)
	for _, x := range v.values {
		w.be(uint64(x), 4)
	}
}
func mpUintPut(w *writer, x uint32) {
	switch {
	case x < 128:
		w.byte(byte(x))
	case x < 256:
		w.byte(0xcc)
		w.be(uint64(x), 1)
	case x < 65536:
		w.byte(0xcd)
		w.be(uint64(x), 2)
	default:
		w.byte(0xce)
		w.be(uint64(x), 4)
	}
}
func mpUintGet(r *reader) uint32 {
	tag := r.byte()
	if tag < 128 {
		return uint32(tag)
	}
	var width int
	var min uint32
	switch tag {
	case 0xcc:
		width, min = 1, 128
	case 0xcd:
		width, min = 2, 256
	case 0xce:
		width, min = 4, 65536
	default:
		fail()
	}
	x := uint32(r.be(width))
	if x < min {
		fail()
	}
	return x
}
func mpTextPut(w *writer, n int) {
	switch {
	case n < 32:
		w.byte(byte(0xa0 + n))
	case n < 256:
		w.byte(0xd9)
		w.be(uint64(n), 1)
	case n < 65536:
		w.byte(0xda)
		w.be(uint64(n), 2)
	default:
		w.byte(0xdb)
		w.be(uint64(n), 4)
	}
}
func mpTextGet(r *reader) int {
	tag := r.byte()
	if tag >= 0xa0 && tag <= 0xbf {
		return int(tag & 31)
	}
	var width int
	var min uint32
	switch tag {
	case 0xd9:
		width, min = 1, 32
	case 0xda:
		width, min = 2, 256
	case 0xdb:
		width, min = 4, 65536
	default:
		fail()
	}
	n := uint32(r.be(width))
	if n < min {
		fail()
	}
	if uint64(n) > uint64(len(r.data)-r.pos) {
		fail()
	}
	return int(n)
}
func cbPut(w *writer, major byte, x uint32) {
	switch {
	case x < 24:
		w.byte(major*32 + byte(x))
	case x < 256:
		w.byte(major*32 + 24)
		w.be(uint64(x), 1)
	case x < 65536:
		w.byte(major*32 + 25)
		w.be(uint64(x), 2)
	default:
		w.byte(major*32 + 26)
		w.be(uint64(x), 4)
	}
}
func cbGet(r *reader, major byte) uint32 {
	tag := r.byte()
	if tag>>5 != major {
		fail()
	}
	x := tag & 31
	if x < 24 {
		return uint32(x)
	}
	var width int
	var min uint32
	switch x {
	case 24:
		width, min = 1, 24
	case 25:
		width, min = 2, 256
	case 26:
		width, min = 4, 65536
	default:
		fail()
	}
	v := uint32(r.be(width))
	if v < min {
		fail()
	}
	return v
}

const mpID = "\x83\xa2id"
const mpText = "\xa4text"
const mpValues = "\xa6values\x93"
const cbID = "\xa3\x62id"
const cbText = "\x64text"
const cbValues = "\x66values\x83"

var mask = [4]byte{0x12, 0x34, 0x56, 0x78}

func encode(fmtName string, input []byte) []byte {
	r := reader{data: input}
	w := writer{}
	for !r.done() {
		start := r.pos
		v := rawGet(&r)
		switch fmtName {
		case "protobuf":
			b, p := writer{}, writer{}
			for _, x := range v.values {
				p.varint(x)
			}
			b.byte(8)
			b.varint(v.id)
			b.byte(18)
			b.varint(uint32(len(v.text)))
			b.put(v.text)
			b.byte(26)
			b.varint(uint32(len(p.data)))
			b.put(p.data)
			if uint64(len(b.data)) > 0xffffffff {
				fail()
			}
			w.varint(uint32(len(b.data)))
			w.put(b.data)
		case "msgpack":
			w.str(mpID)
			mpUintPut(&w, v.id)
			w.str(mpText)
			mpTextPut(&w, len(v.text))
			w.put(v.text)
			w.str(mpValues)
			for _, x := range v.values {
				mpUintPut(&w, x)
			}
		case "cbor":
			w.str(cbID)
			cbPut(&w, 0, v.id)
			w.str(cbText)
			cbPut(&w, 3, uint32(len(v.text)))
			w.put(v.text)
			w.str(cbValues)
			for _, x := range v.values {
				cbPut(&w, 0, x)
			}
		case "websocket":
			n := r.pos - start
			w.byte(0x82)
			if n < 126 {
				w.byte(0x80 | byte(n))
			} else if n <= 65535 {
				w.byte(0xfe)
				w.be(uint64(n), 2)
			} else {
				w.byte(0xff)
				w.be(uint64(n), 8)
			}
			w.put(mask[:])
			for i := 0; i < n; i++ {
				w.byte(input[start+i] ^ mask[i&3])
			}
		default:
			fail()
		}
	}
	return w.data
}
func decode(fmtName string, input []byte) []byte {
	r := reader{data: input}
	w := writer{}
	for !r.done() {
		v := record{}
		switch fmtName {
		case "protobuf":
			n := r.varint()
			if uint64(n) > uint64(len(r.data)-r.pos) {
				fail()
			}
			b := reader{data: r.take(int(n))}
			b.expect("\x08")
			v.id = b.varint()
			b.expect("\x12")
			n = b.varint()
			if uint64(n) > uint64(len(b.data)-b.pos) {
				fail()
			}
			v.text = b.take(int(n))
			if !utf8.Valid(v.text) {
				fail()
			}
			b.expect("\x1a")
			n = b.varint()
			if uint64(n) > uint64(len(b.data)-b.pos) {
				fail()
			}
			p := reader{data: b.take(int(n))}
			for i := range v.values {
				v.values[i] = p.varint()
			}
			if !b.done() || !p.done() {
				fail()
			}
		case "msgpack":
			r.expect(mpID)
			v.id = mpUintGet(&r)
			r.expect(mpText)
			v.text = r.take(mpTextGet(&r))
			if !utf8.Valid(v.text) {
				fail()
			}
			r.expect(mpValues)
			for i := range v.values {
				v.values[i] = mpUintGet(&r)
			}
		case "cbor":
			r.expect(cbID)
			v.id = cbGet(&r, 0)
			r.expect(cbText)
			n := cbGet(&r, 3)
			if uint64(n) > uint64(len(r.data)-r.pos) {
				fail()
			}
			v.text = r.take(int(n))
			if !utf8.Valid(v.text) {
				fail()
			}
			r.expect(cbValues)
			for i := range v.values {
				v.values[i] = cbGet(&r, 0)
			}
		case "websocket":
			r.expect("\x82")
			tag := r.byte()
			if tag&128 == 0 {
				fail()
			}
			n := uint64(tag & 127)
			if n == 126 {
				n = r.be(2)
				if n < 126 {
					fail()
				}
			} else if n == 127 {
				n = r.be(8)
				if n < 65536 || n>>63 != 0 {
					fail()
				}
			}
			key := r.take(4)
			if n > uint64(len(r.data)-r.pos) {
				fail()
			}
			data := r.take(int(n))
			raw := make([]byte, len(data))
			for i, b := range data {
				raw[i] = b ^ key[i&3]
			}
			b := reader{data: raw}
			v = rawGet(&b)
			if !b.done() {
				fail()
			}
		default:
			fail()
		}
		rawPut(&w, v)
	}
	return w.data
}
func runCodec(fmtName, mode string, input []byte) (output []byte, ok bool) {
	defer func() {
		if e := recover(); e != nil {
			if _, yes := e.(invalid); !yes {
				panic(e)
			}
			ok = false
		}
	}()
	if mode == "encode" {
		output = encode(fmtName, input)
	} else {
		output = decode(fmtName, input)
	}
	ok = true
	return
}
func main() {
	if len(os.Args) != 7 {
		os.Exit(2)
	}
	fmtName, mode := os.Args[1], os.Args[2]
	if (fmtName != "protobuf" && fmtName != "msgpack" && fmtName != "cbor" && fmtName != "websocket") || (mode != "encode" && mode != "decode") {
		os.Exit(2)
	}
	input, e := os.ReadFile(os.Args[3])
	if e != nil {
		os.Exit(2)
	}
	reject := os.Args[4] == "-"
	var expected []byte
	if !reject {
		expected, e = os.ReadFile(os.Args[4])
		if e != nil {
			os.Exit(2)
		}
	}
	samples, e := strconv.Atoi(os.Args[5])
	if e != nil || samples < 1 || samples > 10000 {
		os.Exit(2)
	}
	warmup, e := strconv.Atoi(os.Args[6])
	if e != nil || warmup < 0 || warmup > 10000 {
		os.Exit(2)
	}
	times := make([]int64, 0, samples)
	for i := 0; i < samples+warmup; i++ {
		start := time.Now()
		out, ok := runCodec(fmtName, mode, input)
		elapsed := time.Since(start).Nanoseconds()
		if (reject && ok) || (!reject && (!ok || !bytes.Equal(out, expected))) {
			os.Exit(1)
		}
		if i >= warmup {
			times = append(times, elapsed)
		}
	}
	if reject {
		fmt.Println("{\"rejected\":true}")
	} else {
		j, _ := json.Marshal(map[string][]int64{"ns_per_step": times})
		fmt.Println(string(j))
	}
}
