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

type node struct {
	array    bool
	text     string
	children []node
}
type parser struct {
	data        []byte
	pos, format int
}

func (p *parser) starts(s string) bool { return bytes.HasPrefix(p.data[p.pos:], []byte(s)) }
func (p *parser) eat(s string) {
	if !p.starts(s) {
		panic("unexpected token")
	}
	p.pos += len(s)
}
func (p *parser) ws() {
	for p.pos < len(p.data) && bytes.ContainsRune([]byte(" \t\r\n"), rune(p.data[p.pos])) {
		p.pos++
	}
}
func (p *parser) text() node {
	xml := p.format == 2
	if xml {
		p.eat("<string>")
	} else {
		p.eat("\"")
	}
	out := make([]byte, 0)
	for {
		if p.pos == len(p.data) {
			panic("unterminated string")
		}
		c := p.data[p.pos]
		p.pos++
		if xml && c == '<' {
			p.pos--
			p.eat("</string>")
			break
		}
		if !xml && c == '"' {
			break
		}
		if xml && c == '&' {
			switch {
			case p.starts("amp;"):
				p.eat("amp;")
				c = '&'
			case p.starts("lt;"):
				p.eat("lt;")
				c = '<'
			case p.starts("gt;"):
				p.eat("gt;")
				c = '>'
			case p.starts("quot;"):
				p.eat("quot;")
				c = '"'
			case p.starts("apos;"):
				p.eat("apos;")
				c = '\''
			default:
				panic("entity")
			}
		} else if !xml && c == '\\' {
			if p.pos == len(p.data) {
				panic("escape")
			}
			c = p.data[p.pos]
			p.pos++
			switch c {
			case 'n':
				c = '\n'
			case 't':
				c = '\t'
			case 'r':
				c = '\r'
			case '"', '\\':
			default:
				panic("escape")
			}
		} else if !(c >= 32 && c < 127) && !(xml && (c == '\t' || c == '\r' || c == '\n')) {
			panic("character")
		}
		out = append(out, c)
	}
	return node{text: string(out)}
}
func (p *parser) value() node {
	p.ws()
	if p.pos == len(p.data) {
		panic("missing value")
	}
	open, close := "[", "]"
	if p.format == 2 {
		open, close = "<array>", "</array>"
	} else if p.format == 3 {
		open, close = "(", ")"
	}
	if !p.starts(open) {
		return p.text()
	}
	p.eat(open)
	result := node{array: true}
	for {
		before := p.pos
		p.ws()
		if p.starts(close) {
			p.eat(close)
			return result
		}
		if len(result.children) != 0 && p.format == 3 && before == p.pos {
			panic("missing separator")
		}
		if len(result.children) != 0 && p.format <= 1 {
			p.eat(",")
		}
		result.children = append(result.children, p.value())
	}
}
func (p *parser) parse() node {
	p.ws()
	if p.format == 0 {
		p.eat("value")
		p.ws()
		p.eat("=")
	}
	root := p.value()
	p.ws()
	if p.pos != len(p.data) {
		panic("trailing input")
	}
	return root
}
func writeValue(n node, format int, out *bytes.Buffer) {
	if !n.array {
		if format == 2 {
			out.WriteString("<string>")
		} else {
			out.WriteByte('"')
		}
		for i := 0; i < len(n.text); i++ {
			c := n.text[i]
			switch {
			case format == 2 && c == '&':
				out.WriteString("&amp;")
			case format == 2 && c == '<':
				out.WriteString("&lt;")
			case format == 2 && c == '>':
				out.WriteString("&gt;")
			case format != 2 && c == '"':
				out.WriteString("\\\"")
			case format != 2 && c == '\\':
				out.WriteString("\\\\")
			case format != 2 && c == '\n':
				out.WriteString("\\n")
			case format != 2 && c == '\t':
				out.WriteString("\\t")
			case format != 2 && c == '\r':
				out.WriteString("\\r")
			default:
				out.WriteByte(c)
			}
		}
		if format == 2 {
			out.WriteString("</string>")
		} else {
			out.WriteByte('"')
		}
	} else {
		if format == 2 {
			out.WriteString("<array>")
		} else if format == 3 {
			out.WriteByte('(')
		} else {
			out.WriteByte('[')
		}
		for i, child := range n.children {
			if i != 0 {
				if format == 3 {
					out.WriteByte(' ')
				} else if format <= 1 {
					out.WriteByte(',')
				}
			}
			writeValue(child, format, out)
		}
		if format == 2 {
			out.WriteString("</array>")
		} else if format == 3 {
			out.WriteByte(')')
		} else {
			out.WriteByte(']')
		}
	}
}
func serialize(root node, format int) []byte {
	var out bytes.Buffer
	if format == 0 {
		out.WriteString("value=")
	}
	writeValue(root, format, &out)
	out.WriteByte('\n')
	return out.Bytes()
}
func allocated() uint64 { var m runtime.MemStats; runtime.ReadMemStats(&m); return m.Mallocs }
func main() {
	if len(os.Args) != 5 {
		panic("usage")
	}
	data, err := os.ReadFile(os.Args[1])
	if err != nil {
		panic(err)
	}
	format, err := strconv.Atoi(os.Args[2])
	if err != nil || format < 0 || format > 3 {
		panic("format")
	}
	before := allocated()
	start := time.Now()
	root := (&parser{data: data, format: format}).parse()
	parseNS := time.Since(start).Nanoseconds()
	parseAlloc := allocated() - before
	before = allocated()
	start = time.Now()
	result := serialize(root, format)
	serializeNS := time.Since(start).Nanoseconds()
	serializeAlloc := allocated() - before
	if err = os.WriteFile(os.Args[3], result, 0600); err != nil {
		panic(err)
	}
	if err = os.WriteFile(os.Args[4], serialize(root, 3), 0600); err != nil {
		panic(err)
	}
	report := map[string]any{"parse_ns": parseNS, "serialize_ns": serializeNS,
		"parse_allocations": parseAlloc, "serialize_allocations": serializeAlloc}
	output, err := json.Marshal(report)
	if err != nil {
		panic(err)
	}
	fmt.Println(string(output))
}
