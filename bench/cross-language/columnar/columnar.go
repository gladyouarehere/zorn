// Columnar query benchmark: Go port. See README.md for the contract.
// usage: columnar ROWS MODE WARMUP ITERATIONS   (MODE 0 filter, 1 aggregate, 2 join)
package main

import (
	"bufio"
	"fmt"
	"os"
	"strconv"
	"time"
)

const (
	groups         = 65536
	keyMultiplier  = 0x2545F491
	hashMultiplier = 0x9E3779B1
	fnvBasis       = 2166136261
	fnvPrime       = 16777619
	usage          = "usage: columnar ROWS MODE WARMUP ITERATIONS"
)

type table struct {
	n, m                                                     uint32
	cust, grp, quantity, price, discount, date, dkey, region []uint32
}

type result struct {
	count, total uint64
	digest       uint32
}

func fail(what string) {
	fmt.Fprintf(os.Stderr, "columnar: %s\n", what)
	os.Exit(2)
}

func fold(h, v uint32) uint32 { return (h ^ v) * fnvPrime }

func bitsFor(cap uint32) uint32 {
	bits := uint32(0)
	for uint32(1)<<bits < cap {
		bits++
	}
	return bits
}

func capacity(entries uint32) uint32 {
	cap := uint32(1)
	for cap < 2*entries {
		cap *= 2
	}
	return cap
}

func slotOf(key, bits uint32) uint32 {
	if bits == 0 {
		return 0
	}
	return (key * hashMultiplier) >> (32 - bits)
}

func generate(n uint32) *table {
	m := n / 8
	if m == 0 {
		m = 1
	}
	t := &table{n: n, m: m,
		cust: make([]uint32, n), grp: make([]uint32, n), quantity: make([]uint32, n),
		price: make([]uint32, n), discount: make([]uint32, n), date: make([]uint32, n),
		dkey: make([]uint32, m), region: make([]uint32, m)}
	x := uint32(2463534242)
	next := func() uint32 {
		x ^= x << 13
		x ^= x >> 17
		x ^= x << 5
		return x
	}
	domain := m + m/4
	for j := uint32(0); j < m; j++ {
		t.dkey[j] = (j * keyMultiplier) & 0x7FFFFFFF
		t.region[j] = next() % 25
	}
	for i := uint32(0); i < n; i++ {
		t.cust[i] = ((next() % domain) * keyMultiplier) & 0x7FFFFFFF
		t.grp[i] = (next()%groups)*7919 + 1
		t.quantity[i] = next()%50 + 1
		t.price[i] = next()%100000 + 100
		t.discount[i] = next() % 11
		t.date[i] = next() % 2557
	}
	return t
}

func (t *table) revenue(i uint32) uint32 { return t.price[i] * (100 - t.discount[i]) }

func filter(t *table) result {
	var sel []uint32
	for i := uint32(0); i < t.n; i++ {
		if t.date[i] >= 365 && t.date[i] < 1460 && t.discount[i] >= 2 && t.discount[i] <= 8 &&
			t.quantity[i] < 30 {
			sel = append(sel, i)
		}
	}
	r := result{count: uint64(len(sel))}
	for _, i := range sel {
		rev := t.revenue(i)
		r.total += uint64(rev)
		r.digest += fold(fold(fnvBasis, i), rev)
	}
	return r
}

func aggregate(t *table) result {
	cap := capacity(min(t.n, groups))
	bits, mask := bitsFor(cap), cap-1
	slots := make([]uint32, cap)
	var key, count, qty, low, high []uint32
	var sum []uint64
	for i := uint32(0); i < t.n; i++ {
		k := t.grp[i]
		s := slotOf(k, bits)
		var g uint32
		for {
			g = slots[s]
			if g == 0 || key[g-1] == k {
				break
			}
			s = (s + 1) & mask
		}
		rev, p := t.revenue(i), t.price[i]
		if g == 0 {
			slots[s] = uint32(len(key)) + 1
			key = append(key, k)
			count = append(count, 1)
			qty = append(qty, t.quantity[i])
			low = append(low, p)
			high = append(high, p)
			sum = append(sum, uint64(rev))
		} else {
			g--
			count[g]++
			qty[g] += t.quantity[i]
			sum[g] += uint64(rev)
			if p < low[g] {
				low[g] = p
			}
			if p > high[g] {
				high[g] = p
			}
		}
	}
	r := result{count: uint64(len(key))}
	for g := range key {
		h := fold(fold(fold(fnvBasis, key[g]), count[g]), qty[g])
		h = fold(fold(h, uint32(sum[g])), uint32(sum[g]>>32))
		r.digest += fold(fold(h, low[g]), high[g])
		r.total += sum[g]
	}
	return r
}

func join(t *table) result {
	cap := capacity(t.m)
	bits, mask := bitsFor(cap), cap-1
	slots := make([]uint32, cap)
	for j := uint32(0); j < t.m; j++ {
		s := slotOf(t.dkey[j], bits)
		for slots[s] != 0 {
			s = (s + 1) & mask
		}
		slots[s] = j + 1
	}
	var left, right []uint32
	for i := uint32(0); i < t.n; i++ {
		k := t.cust[i]
		s := slotOf(k, bits)
		for e := slots[s]; e != 0; e = slots[s] {
			if t.dkey[e-1] == k {
				left = append(left, i)
				right = append(right, e-1)
				break
			}
			s = (s + 1) & mask
		}
	}
	r := result{count: uint64(len(left))}
	for k, i := range left {
		j := right[k]
		region := t.region[j]
		r.total += uint64(t.revenue(i)) * uint64(region+1)
		r.digest += fold(fold(fold(fnvBasis, i), j), region)
	}
	return r
}

func arg(s string, max uint64) uint32 {
	if s == "" || s[0] < '0' || s[0] > '9' {
		fail(usage)
	}
	v, err := strconv.ParseUint(s, 10, 64)
	if err != nil || v > max {
		fail(usage)
	}
	return uint32(v)
}

func main() {
	if len(os.Args) != 5 {
		fail(usage)
	}
	n, mode := arg(os.Args[1], 1<<24), arg(os.Args[2], 2)
	warmup, iterations := arg(os.Args[3], 1000), arg(os.Args[4], 1000)
	if n == 0 {
		fail("ROWS must be positive")
	}
	names := [...]string{"filter", "aggregate", "join"}
	run := [...]func(*table) result{filter, aggregate, join}[mode]
	start := time.Now()
	t := generate(n)
	generateNs := time.Since(start).Nanoseconds()
	results := make([]result, iterations)
	elapsed := make([]int64, iterations)
	for k := uint32(0); k < warmup; k++ {
		run(t)
	}
	for k := range results {
		start = time.Now()
		results[k] = run(t)
		elapsed[k] = time.Since(start).Nanoseconds()
	}
	out := bufio.NewWriter(os.Stdout)
	fmt.Fprintf(out, `{"rows":%d,"mode":"%s","generate_ns":%d`, n, names[mode], generateNs)
	fields := [...]string{"elapsed_ns", "counts", "totals", "digests"}
	for f, name := range fields {
		fmt.Fprintf(out, `,"%s":[`, name)
		for k, r := range results {
			if k > 0 {
				out.WriteByte(',')
			}
			switch f {
			case 0:
				fmt.Fprint(out, elapsed[k])
			case 1:
				fmt.Fprint(out, r.count)
			case 2:
				fmt.Fprint(out, r.total)
			default:
				fmt.Fprint(out, r.digest)
			}
		}
		out.WriteByte(']')
	}
	out.WriteString("}\n")
	out.Flush()
}
