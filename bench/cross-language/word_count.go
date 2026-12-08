// Port of the stdin workload in examples/word-count/word-count.zorn.
package main

import (
	"bufio"
	"errors"
	"io"
	"strconv"
	"unicode"
	"unicode/utf8"
)

type wordEntry struct {
	key   string
	count uint64
}

type wordCounts struct {
	entries []wordEntry
	buckets []int // 0 is empty; occupied buckets store the entry index plus 1.
}

func wordHash(key string) uint64 {
	hash := uint64(14695981039346656037)
	for i := 0; i < len(key); i++ {
		hash = (hash ^ uint64(key[i])) * 1099511628211
	}
	return hash
}

func (counts *wordCounts) slot(key string) int {
	slot := int(wordHash(key) % uint64(len(counts.buckets)))
	for counts.buckets[slot] != 0 && counts.entries[counts.buckets[slot]-1].key != key {
		slot = (slot + 1) % len(counts.buckets)
	}
	return slot
}

func (counts *wordCounts) add(key string) {
	buckets := len(counts.buckets)
	if buckets != 0 {
		if index := counts.buckets[counts.slot(key)]; index != 0 {
			counts.entries[index-1].count++
			return
		}
	}
	if len(counts.entries)+1 > buckets/2 {
		counts.buckets = make([]int, max(16, 2*buckets))
		for i, entry := range counts.entries {
			counts.buckets[counts.slot(entry.key)] = i + 1
		}
	}
	slot := counts.slot(key)
	counts.entries = append(counts.entries, wordEntry{key: key, count: 1})
	counts.buckets[slot] = len(counts.entries)
}

func sortedWordOrder(entries []wordEntry) []int {
	order := make([]int, len(entries))
	for i := range order {
		order[i] = i
	}
	sift := func(parent, end int) {
		for parent < end/2 {
			child := parent*2 + 1
			if child+1 < end && entries[order[child]].key < entries[order[child+1]].key {
				child++
			}
			if entries[order[parent]].key >= entries[order[child]].key {
				return
			}
			order[parent], order[child] = order[child], order[parent]
			parent = child
		}
	}
	for start := len(order)/2 - 1; start >= 0; start-- {
		sift(start, len(order))
	}
	for end := len(order) - 1; end > 0; end-- {
		order[0], order[end] = order[end], order[0]
		sift(0, end)
	}
	return order
}

func wordCount(input io.Reader, output io.Writer) error {
	reader := bufio.NewReaderSize(input, 4096)
	var counts wordCounts
	var word []byte
	for {
		scalar, width, err := reader.ReadRune()
		if err != nil && err != io.EOF {
			return err
		}
		if scalar == utf8.RuneError && width == 1 {
			return errors.New("word-count: input is not valid UTF-8")
		}
		if err == io.EOF || unicode.IsSpace(scalar) {
			if len(word) != 0 {
				counts.add(string(word))
				word = word[:0]
			}
		} else {
			word = utf8.AppendRune(word, scalar)
		}
		if err == io.EOF {
			break
		}
	}

	var line []byte
	for _, index := range sortedWordOrder(counts.entries) {
		entry := counts.entries[index]
		line = append(line[:0], entry.key...)
		line = append(line, '\t')
		line = strconv.AppendUint(line, entry.count, 10)
		line = append(line, '\n')
		if _, err := output.Write(line); err != nil {
			return err
		}
	}
	return nil
}
