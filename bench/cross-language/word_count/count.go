package main

import (
    "bufio"
    "fmt"
    "os"
    "sort"
    "unicode/utf8"
)

func whitespace(c rune) bool {
    return (c >= 9 && c <= 13) || c == 32 || c == 0x85 || c == 0xa0 ||
        c == 0x1680 || (c >= 0x2000 && c <= 0x200a) ||
        c == 0x2028 || c == 0x2029 || c == 0x202f || c == 0x205f || c == 0x3000
}
func run() error {
    if len(os.Args) != 2 { return fmt.Errorf("expected input path") }
    data, err := os.ReadFile(os.Args[1]); if err != nil { return err }
    if !utf8.Valid(data) { return fmt.Errorf("invalid UTF-8") }
    text := string(data)
    counts := make(map[string]uint64)
    start := 0
    for pos, c := range text {
        if whitespace(c) {
            if pos > start { counts[text[start:pos]]++ }
            start = pos + utf8.RuneLen(c)
        }
    }
    if len(text) > start { counts[text[start:]]++ }
    keys := make([]string, 0, len(counts))
    for key := range counts { keys = append(keys, key) }
    sort.Strings(keys)
    out := bufio.NewWriter(os.Stdout)
    for _, key := range keys {
        if _, err := fmt.Fprintf(out, "%s\t%d\n", key, counts[key]); err != nil { return err }
    }
    return out.Flush()
}
func main() { if err := run(); err != nil { fmt.Fprintln(os.Stderr, err); os.Exit(1) } }
