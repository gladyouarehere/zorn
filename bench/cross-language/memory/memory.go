package main

import (
	"bufio"
	"encoding/json"
	"fmt"
	"os"
	"runtime"
	"strconv"
	"time"
)

func makeTable(count int) [][]byte {
	table := make([][]byte, count)
	for i := range table {
		block := make([]byte, 4096)
		block[0], block[4095] = 1, 2
		table[i] = block
	}
	return table
}

func checksum(table [][]byte) uint64 {
	var sum uint64
	for _, block := range table {
		sum += uint64(block[0]) + uint64(block[4095])
	}
	return sum
}

func checkpoint(phase string, table [][]byte, input *bufio.Reader) {
	fmt.Printf("{\"phase\":\"%s\",\"checksum\":%d}\n", phase, checksum(table))
	if line, err := input.ReadString('\n'); err != nil || line != "\n" {
		panic("checkpoint closed")
	}
	runtime.KeepAlive(table)
}

func main() {
	count, err := strconv.Atoi(os.Args[1])
	if err != nil || count < 1 {
		panic("count")
	}
	warmup, err := strconv.Atoi(os.Args[2])
	if err != nil || warmup < 0 {
		panic("warmup")
	}
	samples, err := strconv.Atoi(os.Args[3])
	if err != nil || samples < 1 {
		panic("samples")
	}
	expected := uint64(count) * 3
	input := bufio.NewReader(os.Stdin)
	retained := makeTable(count)
	if checksum(retained) != expected {
		panic("retained oracle")
	}
	checkpoint("retained", retained, input)
	transient := makeTable(count)
	if checksum(transient) != expected {
		panic("transient oracle")
	}
	checkpoint("transient", transient, input)
	transient = nil
	times := make([]int64, samples)
	for i := 0; i < warmup+samples; i++ {
		start := time.Now()
		transient = makeTable(count)
		if checksum(transient) != expected {
			panic("cycle oracle")
		}
		transient = nil
		elapsed := time.Since(start).Nanoseconds()
		if i >= warmup {
			times[i-warmup] = elapsed
		}
	}
	result := checksum(retained)
	if result != expected {
		panic("retained oracle")
	}
	_ = json.NewEncoder(os.Stdout).Encode(map[string]any{"checksum": result, "cycle_ns": times})
	runtime.KeepAlive(retained)
}
