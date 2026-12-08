// Go regexp control (README.md): counts the lines that contain a match.
// usage: PATTERN INPUT
package main

import (
	"bytes"
	"fmt"
	"os"
	"regexp"
	"time"
)

func readFile(path string) []byte {
	data, err := os.ReadFile(path)
	if err != nil {
		os.Exit(2)
	}
	return data
}

func main() {
	if len(os.Args) != 3 {
		os.Exit(2)
	}
	pattern := readFile(os.Args[1])
	in := readFile(os.Args[2])
	start := time.Now()
	re, err := regexp.Compile(string(pattern))
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	var lines, matched, linesum uint64
	for pos := 0; pos < len(in); {
		end := len(in)
		if i := bytes.IndexByte(in[pos:], '\n'); i >= 0 {
			end = pos + i
		}
		lines++
		if re.Match(in[pos:end]) {
			matched++
			linesum += lines
		}
		pos = end + 1
	}
	elapsed := time.Since(start).Nanoseconds()
	if _, err := fmt.Printf("%d %d %d 0 %d\n", lines, matched, linesum, elapsed); err != nil {
		os.Exit(2)
	}
}
