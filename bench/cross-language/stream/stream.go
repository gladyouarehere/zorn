package main

import (
	"bytes"
	"encoding/binary"
	"fmt"
	"os"
	"regexp"
	"sort"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"
)

func whitespace(c rune) bool {
	return (c >= 9 && c <= 13) || c == 32 || c == 0x85 || c == 0xa0 ||
		c == 0x1680 || (c >= 0x2000 && c <= 0x200a) ||
		c == 0x2028 || c == 0x2029 || c == 0x202f || c == 0x205f || c == 0x3000
}

func words(data []byte) ([]byte, bool) {
	if !utf8.Valid(data) {
		return nil, false
	}
	counts := make(map[string]uint64)
	text := string(data)
	start := 0
	for at, scalar := range text {
		if whitespace(scalar) {
			if at > start {
				counts[text[start:at]]++
			}
			start = at + utf8.RuneLen(scalar)
		}
	}
	if len(text) > start {
		counts[text[start:]]++
	}
	keys := make([]string, 0, len(counts))
	for word := range counts {
		keys = append(keys, word)
	}
	sort.Strings(keys)
	var out []byte
	for _, word := range keys {
		out = append(out, word...)
		out = append(out, '\t')
		out = strconv.AppendUint(out, counts[word], 10)
		out = append(out, '\n')
	}
	return out, true
}

const token = "[!#$%&'*+.\x60^_|~0-9A-Za-z-]+"

var requestLine = regexp.MustCompile("^(" + token + ") (/[!-~]*) HTTP/1\\.([01])$")
var header = regexp.MustCompile("^(" + token + "):([\\t -~]*)$")

func request(data, out []byte) []byte {
	lines := bytes.Split(data, []byte("\r\n"))
	start := requestLine.FindSubmatch(lines[0])
	if start == nil || len(lines) < 3 || len(lines[len(lines)-1]) != 0 || len(lines[len(lines)-2]) != 0 {
		return append(out, "I\n"...)
	}
	host := false
	for _, line := range lines[1 : len(lines)-2] {
		match := header.FindSubmatch(line)
		if match == nil {
			return append(out, "I\n"...)
		}
		switch strings.ToLower(string(match[1])) {
		case "content-length", "transfer-encoding":
			return append(out, "I\n"...)
		case "host":
			if host || len(bytes.Trim(match[2], " \t")) == 0 {
				return append(out, "I\n"...)
			}
			host = true
		}
	}
	if start[3][0] == '1' && !host {
		return append(out, "I\n"...)
	}
	method := byte('O')
	if string(start[1]) == "GET" {
		method = 'G'
	}
	out = append(out, method, '\t')
	out = append(out, start[2]...)
	return append(out, '\n')
}

func http(data []byte) ([]byte, bool) {
	var out []byte
	for len(data) != 0 {
		if len(data) < 2 {
			return nil, false
		}
		width := int(binary.LittleEndian.Uint16(data))
		data = data[2:]
		if width > len(data) {
			return nil, false
		}
		if width > 8192 {
			out = append(out, "L\n"...)
		} else {
			out = request(data[:width], out)
		}
		data = data[width:]
	}
	return out, true
}

func main() {
	data, err := os.ReadFile(os.Args[2])
	iterations, countErr := strconv.Atoi(os.Args[3])
	if err != nil || countErr != nil || iterations < 1 {
		os.Exit(2)
	}
	work := words
	if os.Args[1] == "http" {
		work = http
	}
	for i := 0; i < iterations; i++ {
		start := time.Now()
		out, ok := work(data)
		elapsed := time.Since(start)
		if !ok {
			os.Exit(3)
		}
		if _, err := os.Stdout.Write(out); err != nil {
			os.Exit(2)
		}
		fmt.Fprintln(os.Stderr, elapsed.Nanoseconds())
	}
}
