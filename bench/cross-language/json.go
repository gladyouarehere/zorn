// Recursive-descent port of AWFY Json (MIT, see AWFY-LICENSE.md).
package main

import (
	"encoding/json"
	"os"
	"runtime"
	"strconv"
	"strings"
	"time"
)

type value struct {
	kind    byte
	text    string
	boolean bool
	array   []*value
	object  []member
}
type member struct {
	name  string
	value *value
}
type parser struct {
	input string
	pos   int
}

func (p *parser) peek() byte {
	if p.pos == len(p.input) {
		return 0
	}
	return p.input[p.pos]
}
func (p *parser) take() byte {
	c := p.peek()
	if c == 0 {
		panic("unexpected end of input")
	}
	p.pos++
	return c
}
func (p *parser) expect(c byte) {
	if p.take() != c {
		panic("unexpected character")
	}
}
func (p *parser) whitespace() {
	for p.peek() == ' ' || p.peek() == '\t' || p.peek() == '\r' || p.peek() == '\n' {
		p.pos++
	}
}
func (p *parser) text() string {
	p.expect('"')
	start := p.pos
	var result strings.Builder
	for {
		c := p.peek()
		if c < 32 {
			panic("invalid string")
		}
		if c == '"' {
			result.WriteString(p.input[start:p.pos])
			p.pos++
			return result.String()
		}
		if c == '\\' {
			result.WriteString(p.input[start:p.pos])
			p.pos++
			switch p.take() {
			case '"':
				result.WriteByte('"')
			case '/':
				result.WriteByte('/')
			case '\\':
				result.WriteByte('\\')
			case 'b':
				result.WriteByte('\b')
			case 'f':
				result.WriteByte('\f')
			case 'n':
				result.WriteByte('\n')
			case 'r':
				result.WriteByte('\r')
			case 't':
				result.WriteByte('\t')
			default:
				panic("invalid escape")
			}
			start = p.pos
		} else {
			p.pos++
		}
	}
}
func digit(c byte) bool { return c >= '0' && c <= '9' }
func (p *parser) number() string {
	start := p.pos
	if p.peek() == '-' {
		p.pos++
	}
	first := p.take()
	if !digit(first) {
		panic("expected digit")
	}
	if first != '0' {
		for digit(p.peek()) {
			p.pos++
		}
	}
	if p.peek() == '.' {
		p.pos++
		if !digit(p.peek()) {
			panic("expected fraction")
		}
		for digit(p.peek()) {
			p.pos++
		}
	}
	if p.peek() == 'e' || p.peek() == 'E' {
		p.pos++
		if p.peek() == '+' || p.peek() == '-' {
			p.pos++
		}
		if !digit(p.peek()) {
			panic("expected exponent")
		}
		for digit(p.peek()) {
			p.pos++
		}
	}
	return strings.Clone(p.input[start:p.pos])
}
func (p *parser) value() *value {
	p.whitespace()
	switch p.peek() {
	case '"':
		return &value{kind: 's', text: p.text()}
	case '[':
		p.pos++
		p.whitespace()
		result := &value{kind: 'a'}
		if p.peek() != ']' {
			for {
				result.array = append(result.array, p.value())
				p.whitespace()
				if p.peek() != ',' {
					break
				}
				p.pos++
			}
		}
		p.expect(']')
		return result
	case '{':
		p.pos++
		p.whitespace()
		result := &value{kind: 'o'}
		if p.peek() != '}' {
			for {
				p.whitespace()
				name := p.text()
				p.whitespace()
				p.expect(':')
				result.object = append(result.object, member{name, p.value()})
				p.whitespace()
				if p.peek() != ',' {
					break
				}
				p.pos++
			}
		}
		p.expect('}')
		return result
	case 'n':
		for _, c := range []byte("null") {
			p.expect(c)
		}
		return &value{kind: 'n'}
	case 't':
		for _, c := range []byte("true") {
			p.expect(c)
		}
		return &value{kind: 'b', boolean: true}
	case 'f':
		for _, c := range []byte("false") {
			p.expect(c)
		}
		return &value{kind: 'b'}
	default:
		return &value{kind: 'd', text: p.number()}
	}
}
func (p *parser) parse() *value {
	result := p.value()
	p.whitespace()
	if p.pos != len(p.input) {
		panic("trailing input")
	}
	return result
}
func find(v *value, name string) *value {
	if v.kind != 'o' {
		panic("expected object")
	}
	for i := len(v.object) - 1; i >= 0; i-- {
		if v.object[i].name == name {
			return v.object[i].value
		}
	}
	panic("missing member")
}
func kernel(input string) int {
	p := parser{input: input}
	root := p.parse()
	counter := find(find(root, "head"), "requestCounter")
	if counter.kind != 'd' || counter.text != "4" {
		panic("bad request counter")
	}
	ops := find(root, "operations")
	if ops.kind != 'a' || len(ops.array) != 156 {
		panic("bad operations")
	}
	first := ops.array[0]
	if first.kind != 'a' || len(first.array) != 2 || first.array[0].kind != 's' ||
		first.array[0].text != "destroy" || first.array[1].kind != 's' || first.array[1].text != "w54" {
		panic("bad first operation")
	}
	runtime.KeepAlive(root)
	return len(ops.array)
}
func main() {
	if len(os.Args) != 4 {
		panic("fixture warmup samples")
	}
	data, err := os.ReadFile(os.Args[1])
	if err != nil {
		panic(err)
	}
	warmup, err := strconv.Atoi(os.Args[2])
	if err != nil || warmup < 0 {
		panic("warmup")
	}
	samples, err := strconv.Atoi(os.Args[3])
	if err != nil || samples < 1 {
		panic("samples")
	}
	input := string(data)
	first := kernel(input)
	for i := 0; i < warmup; i++ {
		kernel(input)
	}
	times := make([]int64, samples)
	last := 0
	for i := range times {
		start := time.Now()
		last = kernel(input)
		times[i] = time.Since(start).Nanoseconds()
	}
	if err := json.NewEncoder(os.Stdout).Encode(map[string]any{
		"result": first, "result_final": last, "ns_per_step": times,
	}); err != nil {
		panic(err)
	}
}
