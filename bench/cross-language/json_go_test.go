package main

import "testing"

func TestNestedValues(t *testing.T) {
	p := parser{input: ` {"array":[null,true,false,-12.5e+2,"A\n\"B","λ",{},[]],"dup":1,"dup":2} `}
	root := p.parse()
	values := find(root, "array").array
	if len(values) != 8 || values[0].kind != 'n' || values[1].kind != 'b' || !values[1].boolean ||
		values[2].kind != 'b' || values[2].boolean || values[3].kind != 'd' || values[3].text != "-12.5e+2" ||
		values[4].kind != 's' || values[4].text != "A\n\"B" || values[5].text != "λ" ||
		values[6].kind != 'o' || len(values[6].object) != 0 || values[7].kind != 'a' ||
		len(values[7].array) != 0 || find(root, "dup").text != "2" {
		t.Fatal("parsed tree does not preserve the input")
	}
}

func TestRejectMalformed(t *testing.T) {
	for _, input := range []string{`[1,]`, `{"a":1,}`, `01`, `1e+`, `"bad\q"`} {
		t.Run(input, func(t *testing.T) {
			defer func() {
				if recover() == nil {
					t.Error("accepted malformed input")
				}
			}()
			p := parser{input: input}
			p.parse()
		})
	}
}
