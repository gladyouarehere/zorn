package main

import (
	"fmt"
	"os"
	"strconv"
	"time"
)

func fingerprint(m map[string]uint64) uint32 {
	var sum uint32
	for key, value := range m {
		h := uint32(2166136261)
		for i := 0; i < len(key); i++ {
			h = (h ^ uint32(key[i])) * 16777619
		}
		sum += h ^ uint32(value)
	}
	return sum
}

func main() {
	if len(os.Args) != 3 {
		panic("usage: map n operation")
	}
	n, err := strconv.Atoi(os.Args[1])
	if err != nil {
		panic(err)
	}
	op, err := strconv.Atoi(os.Args[2])
	if err != nil {
		panic(err)
	}
	if n <= 0 || n >= 1000000 || op < 0 || op > 8 {
		panic("invalid input")
	}
	keys := make([]string, n*2)
	for i := range keys {
		keys[i] = fmt.Sprintf("%08x", i)
	}
	bands := uint32(0)
	for bound := 1; bound <= n; bound *= 2 {
		bands++
	}
	random := uint32(1)
	ranks := make([]int, (n+1)/2)
	for i := range ranks {
		random = random*1664525 + 1013904223
		band := (random >> 8) % bands
		random = random*1664525 + 1013904223
		width := 1 << band
		ranks[i] = (width - 1 + int(random>>8)%width) % n
	}
	m := make(map[string]uint64)
	if op != 0 && op != 8 {
		for i := 0; i < n; i++ {
			m[keys[i]] = uint64(i + 1)
		}
	}
	var result uint32
	start := time.Now()
	switch op {
	case 0, 8:
		if op == 8 {
			m = make(map[string]uint64, n)
		}
		for i := 0; i < n; i++ {
			m[keys[i]] = uint64(i + 1)
			result++
		}
	case 1:
		for i := 0; i < n; i++ {
			result += uint32(m[keys[i]])
		}
	case 2:
		for i := 0; i < n; i++ {
			if _, ok := m[keys[n+i]]; !ok {
				result++
			}
		}
	case 3:
		for i := 0; i < n; i++ {
			rank := ranks[i/2]
			if i%2 == 0 {
				result += uint32(m[keys[rank]])
			} else if _, ok := m[keys[n+rank]]; !ok {
				result++
			}
		}
	case 4:
		for i := 0; i < n; i++ {
			m[keys[i]]++
			result += uint32(m[keys[i]])
		}
	case 5:
		for i := 0; i < n; i++ {
			if _, ok := m[keys[i]]; !ok {
				panic("missing churn key")
			}
			delete(m, keys[i])
			m[keys[i]] = uint64(i + 2)
			result++
		}
	case 6:
		for i := 0; i < n; i++ {
			if _, ok := m[keys[i]]; ok {
				delete(m, keys[i])
				result++
			}
		}
	case 7:
		result = fingerprint(m)
	}
	ns := time.Since(start).Nanoseconds()
	expectedLen := n
	if op == 6 {
		expectedLen = 0
	}
	if len(m) != expectedLen {
		panic("incorrect size")
	}
	fmt.Printf("{\"result\":%d,\"fingerprint\":%d,\"ns\":%d}\n", result, fingerprint(m), ns)
}
