package main

import (
	"fmt"
	"math/bits"
	"os"
	"strconv"
	"strings"
	"time"
)

var k = [64]uint32{
	0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
	0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
	0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
	0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
	0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
	0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
	0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
	0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2}

func ror(x uint32, n int) uint32 { return bits.RotateLeft32(x, -n) }
func sha256(data []byte) [8]uint32 {
	h := [8]uint32{0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19}
	n := len(data)
	total := ((n + 72) / 64) * 64
	length := uint64(n) * 8
	for block := 0; block < total; block += 64 {
		var w [64]uint32
		for i := 0; i < 16; i++ {
			for j := 0; j < 4; j++ {
				p := block + i*4 + j
				var b uint32
				if p < n {
					b = uint32(data[p])
				} else if p == n {
					b = 128
				} else if p >= total-8 {
					b = uint32((length >> ((total - 1 - p) * 8)) & 255)
				}
				w[i] = w[i]<<8 | b
			}
		}
		for i := 16; i < 64; i++ {
			x, y := w[i-15], w[i-2]
			w[i] = w[i-16] + (ror(x, 7) ^ ror(x, 18) ^ (x >> 3)) + w[i-7] + (ror(y, 17) ^ ror(y, 19) ^ (y >> 10))
		}
		a, b, c, d, e, f, g, z := h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]
		for i := 0; i < 64; i++ {
			t1 := z + (ror(e, 6) ^ ror(e, 11) ^ ror(e, 25)) + ((e & f) ^ (^e & g)) + k[i] + w[i]
			t2 := (ror(a, 2) ^ ror(a, 13) ^ ror(a, 22)) + ((a & b) ^ (a & c) ^ (b & c))
			z = g
			g = f
			f = e
			e = d + t1
			d = c
			c = b
			b = a
			a = t1 + t2
		}
		for i, v := range [8]uint32{a, b, c, d, e, f, g, z} {
			h[i] += v
		}
	}
	return h
}
func crc32(data []byte) uint32 {
	var t [256]uint32
	for i := range t {
		c := uint32(i)
		for j := 0; j < 8; j++ {
			if c&1 != 0 {
				c = c>>1 ^ 0xedb88320
			} else {
				c >>= 1
			}
		}
		t[i] = c
	}
	c := uint32(0xffffffff)
	for _, b := range data {
		c = t[(c^uint32(b))&255] ^ (c >> 8)
	}
	return c ^ 0xffffffff
}
func fnv1a(data []byte) uint32 {
	h := uint32(2166136261)
	for _, b := range data {
		h = (h ^ uint32(b)) * 16777619
	}
	return h
}
func ext(out []byte, n int) []byte {
	for n >= 255 {
		out = append(out, 255)
		n -= 255
	}
	return append(out, byte(n))
}
func min(a, b int) int {
	if a < b {
		return a
	}
	return b
}
func compress(data, out []byte) []byte {
	out = out[:0]
	n := len(data)
	anchor, pos := 0, 0
	var table [4096]uint32
	for pos+12 <= n {
		word := uint32(data[pos]) | uint32(data[pos+1])<<8 | uint32(data[pos+2])<<16 | uint32(data[pos+3])<<24
		slot := (word * 2654435761) >> 20
		previous := table[slot]
		table[slot] = uint32(pos + 1)
		if previous == 0 {
			pos++
			continue
		}
		candidate := int(previous - 1)
		offset := pos - candidate
		if offset > 65535 || data[candidate] != data[pos] || data[candidate+1] != data[pos+1] || data[candidate+2] != data[pos+2] || data[candidate+3] != data[pos+3] {
			pos++
			continue
		}
		start, length := pos, 4
		for pos+length < n-5 && data[candidate+length] == data[pos+length] {
			length++
		}
		pos += length
		lit, extra := start-anchor, length-4
		out = append(out, byte(min(lit, 15)<<4|min(extra, 15)))
		if lit >= 15 {
			out = ext(out, lit-15)
		}
		out = append(out, data[anchor:start]...)
		out = append(out, byte(offset), byte(offset>>8))
		if extra >= 15 {
			out = ext(out, extra-15)
		}
		anchor = pos
	}
	lit := n - anchor
	out = append(out, byte(min(lit, 15)<<4))
	if lit >= 15 {
		out = ext(out, lit-15)
	}
	return append(out, data[anchor:]...)
}
func decompress(data, out []byte) ([]byte, bool) {
	out = out[:0]
	p, n := 0, len(data)
	for p < n {
		token := data[p]
		p++
		lit := int(token >> 4)
		if lit == 15 {
			for {
				if p == n {
					return out, false
				}
				x := int(data[p])
				p++
				lit += x
				if x != 255 {
					break
				}
			}
		}
		if lit > n-p {
			return out, false
		}
		out = append(out, data[p:p+lit]...)
		p += lit
		if p == n {
			return out, true
		}
		if n-p < 2 {
			return out, false
		}
		offset := int(data[p]) | int(data[p+1])<<8
		p += 2
		if offset == 0 || offset > len(out) {
			return out, false
		}
		length := int(token&15) + 4
		if length == 19 {
			for {
				if p == n {
					return out, false
				}
				x := int(data[p])
				p++
				length += x
				if x != 255 {
					break
				}
			}
		}
		for i := 0; i < length; i++ {
			out = append(out, out[len(out)-offset])
		}
	}
	return out, true
}
func number(s string) int {
	n, e := strconv.Atoi(s)
	if e != nil || n < 0 {
		os.Exit(2)
	}
	return n
}
func main() {
	a := os.Args
	if len(a) != 6 && len(a) != 7 {
		os.Exit(2)
	}
	op, warm, samples := number(a[2]), number(a[3]), number(a[4])
	if op > 3 || samples == 0 {
		os.Exit(2)
	}
	data, e := os.ReadFile(a[1])
	if e != nil {
		panic(e)
	}
	compressed, output := []byte{}, []byte{}
	times := []string{}
	digest := ""
	for i := 0; i < warm+samples; i++ {
		start := time.Now()
		var h [8]uint32
		valid := true
		switch op {
		case 0:
			h = sha256(data)
		case 1:
			h[0] = crc32(data)
		case 2:
			h[0] = fnv1a(data)
		default:
			compressed = compress(data, compressed)
			output, valid = decompress(compressed, output)
		}
		ns := time.Since(start).Nanoseconds()
		if op == 3 {
			if !valid || string(output) != string(data) {
				fmt.Fprintln(os.Stderr, "roundtrip mismatch")
				os.Exit(2)
			}
		} else {
			var b strings.Builder
			count := 1
			if op == 0 {
				count = 8
			}
			for _, v := range h[:count] {
				fmt.Fprintf(&b, "%08x", v)
			}
			digest = b.String()
			if digest != a[5] {
				fmt.Fprintln(os.Stderr, "digest mismatch", digest)
				os.Exit(2)
			}
		}
		if i >= warm {
			times = append(times, strconv.FormatInt(ns, 10))
		}
	}
	if op == 3 && len(a) == 7 {
		if e := os.WriteFile(a[6], compressed, 0600); e != nil {
			panic(e)
		}
	}
	fmt.Printf("{\"digest\":\"%s\",\"ns_per_step\":[%s]}\n", digest, strings.Join(times, ","))
}
