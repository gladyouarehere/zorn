package main

import (
	"bytes"
	"encoding/json"
	"fmt"
	"os"
	"runtime"
	"strconv"
	"time"
)

type memoryStats struct {
	Mallocs    uint64 `json:"mallocs"`
	TotalAlloc uint64 `json:"total_alloc_bytes"`
	NumGC      uint32 `json:"num_gc"`
	Pause      uint64 `json:"pause_ns"`
}

func memoryDelta(before, after runtime.MemStats) memoryStats {
	return memoryStats{
		Mallocs:    after.Mallocs - before.Mallocs,
		TotalAlloc: after.TotalAlloc - before.TotalAlloc,
		NumGC:      after.NumGC - before.NumGC,
		Pause:      after.PauseTotalNs - before.PauseTotalNs,
	}
}

func report(value any) {
	if err := json.NewEncoder(os.Stdout).Encode(value); err != nil {
		panic(err)
	}
}

func measure[T int | float64](invoke func() T, warmup, steps, samples int) {
	start := time.Now()
	first := invoke()
	firstNS := time.Since(start).Nanoseconds()
	report(map[string]any{"result": first, "first_ns": firstNS})

	var before, after runtime.MemStats
	times := make([]float64, samples)
	runtime.ReadMemStats(&before)
	for range warmup {
		invoke()
	}
	last := first
	for i := range times {
		start := time.Now()
		for range steps {
			last = invoke()
		}
		times[i] = float64(time.Since(start).Nanoseconds()) / float64(steps)
	}
	runtime.ReadMemStats(&after)
	report(map[string]any{
		"result_final": last,
		"ns_per_step":  times,
		"memstats":     memoryDelta(before, after),
	})
}

func integer(arg string, min, max int) int {
	value, err := strconv.Atoi(arg)
	if err != nil || value < min || value > max {
		panic(fmt.Sprintf("invalid integer argument %q (%d..%d)", arg, min, max))
	}
	return value
}

func readFile(path string) []byte {
	data, err := os.ReadFile(path)
	if err != nil {
		panic(err)
	}
	return data
}

func main() {
	if _, err := fmt.Fprintln(os.Stdout, `{"started":true}`); err != nil {
		panic(err)
	}
	if len(os.Args) < 2 {
		panic("missing Go workload")
	}
	name, args := os.Args[1], os.Args[2:]
	if name == "http" && len(args) == 0 {
		serveHTTP()
		return
	}
	maxInt := int(^uint(0) >> 1)
	if name == "list-memory" && len(args) == 0 {
		runtime.GC()
		var before, peak runtime.MemStats
		runtime.ReadMemStats(&before)
		result := listKernelWithProbe(func() { runtime.ReadMemStats(&peak) })
		report(map[string]any{"result": result, "baseline_heap_bytes": before.HeapAlloc,
			"peak_heap_bytes": peak.HeapAlloc})
		return
	}
	if name == "nbody" && len(args) == 5 {
		measureNBody(args, maxInt)
		return
	}
	if name == "word-count" && len(args) == 4 {
		data, expected := readFile(args[0]), readFile(args[1])
		measure(func() int {
			var out bytes.Buffer
			if err := wordCount(bytes.NewReader(data), &out); err != nil {
				panic(err)
			}
			if !bytes.Equal(out.Bytes(), expected) {
				panic(fmt.Sprintf("word-count byte oracle mismatch: %q", out.Bytes()))
			}
			return out.Len()
		}, integer(args[2], 0, maxInt), 1, integer(args[3], 1, maxInt))
		return
	}
	if len(args) != 5 {
		panic("expected workload, size, oracle, warmup, steps and samples")
	}

	var kernel func(int) int
	var maxSize int
	switch name {
	case "sieve":
		maxSize = sieveCapacity
	case "queens":
		kernel, maxSize = queens, queenCapacity
	case "mandelbrot":
		kernel, maxSize = mandelbrot, maxInt
	case "permute":
		kernel, maxSize = permute, permuteCapacity
	case "storage":
		kernel, maxSize = func(int) int { return storage() }, 7
	case "list":
		kernel, maxSize = func(int) int { return listKernel() }, 15
	case "towers":
		kernel, maxSize = func(int) int { return towersKernel() }, 13
	case "bounce":
		kernel, maxSize = func(int) int { return bounceKernel() }, bounceBallCount
	default:
		panic(fmt.Sprintf("unknown Go workload %q", name))
	}
	minSize := 1
	if name == "storage" || name == "towers" || name == "list" || name == "bounce" {
		minSize = maxSize
	}
	size := integer(args[0], minSize, maxSize)
	if name == "sieve" {
		flags := make([]bool, size)
		kernel = func(int) int { return sieve(flags) }
	}
	expected := integer(args[1], 0, maxInt)
	measure(func() int {
		result := kernel(size)
		if result != expected {
			panic(fmt.Sprintf("oracle mismatch: expected %d, got %d", expected, result))
		}
		return result
	},
		integer(args[2], 0, maxInt), integer(args[3], 1, maxInt), integer(args[4], 1, maxInt))
}
