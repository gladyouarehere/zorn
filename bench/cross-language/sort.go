package main

import (
	"bufio"
	"encoding/json"
	"fmt"
	"os"
	"strconv"
	"time"
)

type Key interface{ int64 | string }

func quick[T Key](a []T, lo, hi int) {
	if hi-lo < 2 {
		return
	}
	pivot := a[lo+(hi-lo)/2]
	lt, i, gt := lo, lo, hi
	for i < gt {
		if a[i] < pivot {
			a[lt], a[i] = a[i], a[lt]
			lt++
			i++
		} else if a[i] > pivot {
			gt--
			a[i], a[gt] = a[gt], a[i]
		} else {
			i++
		}
	}
	quick(a, lo, lt)
	quick(a, gt, hi)
}
func mergeSort[T Key](a, b []T) ([]T, []T) {
	n := len(a)
	for width := 1; width < n; width *= 2 {
		for start := 0; start < n; {
			mid := min(start+width, n)
			end := min(mid+width, n)
			left, right, out := start, mid, start
			for left < mid && right < end {
				if a[left] <= a[right] {
					b[out] = a[left]
					left++
				} else {
					b[out] = a[right]
					right++
				}
				out++
			}
			for left < mid {
				b[out] = a[left]
				left++
				out++
			}
			for right < end {
				b[out] = a[right]
				right++
				out++
			}
			start = end
		}
		a, b = b, a
	}
	return a, b
}
func sift[T Key](a []T, root, end int) {
	for root*2+1 < end {
		child := root*2 + 1
		if child+1 < end && a[child] < a[child+1] {
			child++
		}
		if a[root] >= a[child] {
			return
		}
		a[root], a[child] = a[child], a[root]
		root = child
	}
}
func heapSort[T Key](a []T) {
	for start := len(a) / 2; start > 0; {
		start--
		sift(a, start, len(a))
	}
	for end := len(a); end > 1; {
		end--
		a[0], a[end] = a[end], a[0]
		sift(a, 0, end)
	}
}
func digit[T Key](v T, pass int) int {
	switch x := any(v).(type) {
	case int64:
		return int((uint32(x+2147483648) >> (pass * 8)) & 255)
	case string:
		return int(x[9-pass])
	default:
		panic("invalid key")
	}
}
func radixSort[T Key](a, b []T, text bool) ([]T, []T) {
	passes := 4
	if text {
		passes = 10
	}
	for pass := 0; pass < passes; pass++ {
		var count [256]int
		for _, v := range a {
			count[digit(v, pass)]++
		}
		pos := 0
		for d := 0; d < 256; d++ {
			length := count[d]
			count[d] = pos
			pos += length
		}
		for _, v := range a {
			d := digit(v, pass)
			b[count[d]] = v
			count[d]++
		}
		a, b = b, a
	}
	return a, b
}
func searches[T Key](a []T, answers []int, text bool) {
	var missing T
	if text {
		missing = any("~~~~~~~~~~").(T)
	} else {
		missing = any(int64(2147483648)).(T)
	}
	for q := range a {
		key := missing
		if q%2 == 0 {
			key = a[(q*7919)%len(a)]
		}
		lo, hi := 0, len(a)
		for lo < hi {
			mid := lo + (hi-lo)/2
			if a[mid] < key {
				lo = mid + 1
			} else {
				hi = mid
			}
		}
		answers[q] = lo
	}
}
func hash[T Key](v T) uint32 {
	h := uint32(2166136261)
	switch x := any(v).(type) {
	case int64:
		if x < -2147483648 || x > 2147483647 {
			panic("integer outside input range")
		}
		u := uint32(x + 2147483648)
		for i := 0; i < 4; i++ {
			h = (h ^ ((u >> (i * 8)) & 255)) * 16777619
		}
	case string:
		for i := 0; i < len(x); i++ {
			h = (h ^ uint32(x[i])) * 16777619
		}
	}
	return h
}
func verify[T Key](a []T, answers []int, expected uint64) {
	var x, sum uint32
	for i, v := range a {
		if i > 0 && a[i-1] > v {
			panic("not sorted")
		}
		h := hash(v)
		x ^= h
		sum += h
		if answers != nil {
			answer := answers[i]
			if i%2 != 0 {
				if answer != len(a) {
					panic("missing key found")
				}
			} else {
				key := a[(i*7919)%len(a)]
				if answer >= len(a) || a[answer] != key || (answer > 0 && a[answer-1] >= key) {
					panic("invalid lower bound")
				}
			}
		}
	}
	if (uint64(x)<<32)|uint64(sum) != expected {
		panic("permutation mismatch")
	}
}
func run[T Key](algorithm, path string, warmup, samples int, expected uint64, text bool) {
	f, err := os.Open(path)
	if err != nil {
		panic(err)
	}
	defer f.Close()
	var source []T
	scanner := bufio.NewScanner(f)
	for scanner.Scan() {
		var value T
		if text {
			value = any(scanner.Text()).(T)
		} else {
			v, err := strconv.ParseInt(scanner.Text(), 10, 64)
			if err != nil {
				panic(err)
			}
			value = any(v).(T)
		}
		source = append(source, value)
	}
	if scanner.Err() != nil || len(source) == 0 {
		panic("invalid input")
	}
	times := make([]int64, 0, samples)
	for iteration := 0; iteration < warmup+samples; iteration++ {
		a := append([]T(nil), source...)
		b := make([]T, len(a))
		var answers []int
		if algorithm == "binary_search" {
			answers = make([]int, len(a))
		}
		start := time.Now()
		switch algorithm {
		case "quicksort":
			quick(a, 0, len(a))
		case "mergesort":
			a, b = mergeSort(a, b)
		case "heapsort":
			heapSort(a)
		case "radix":
			a, b = radixSort(a, b, text)
		case "binary_search":
			searches(a, answers, text)
		default:
			panic("invalid algorithm")
		}
		elapsed := time.Since(start).Nanoseconds()
		verify(a, answers, expected)
		if iteration >= warmup {
			times = append(times, elapsed)
		}
	}
	result := struct {
		Checksum string  `json:"checksum"`
		Times    []int64 `json:"ns_per_step"`
	}{fmt.Sprint(expected), times}
	if err := json.NewEncoder(os.Stdout).Encode(result); err != nil {
		panic(err)
	}
}
func main() {
	if len(os.Args) != 7 {
		panic("kind algorithm input warmup samples checksum required")
	}
	warmup, e1 := strconv.Atoi(os.Args[4])
	samples, e2 := strconv.Atoi(os.Args[5])
	expected, e3 := strconv.ParseUint(os.Args[6], 10, 64)
	if e1 != nil || e2 != nil || e3 != nil || warmup < 0 || samples < 1 {
		panic("invalid configuration")
	}
	switch os.Args[1] {
	case "i64":
		run[int64](os.Args[2], os.Args[3], warmup, samples, expected, false)
	case "string":
		run[string](os.Args[2], os.Args[3], warmup, samples, expected, true)
	default:
		panic("invalid kind")
	}
}
