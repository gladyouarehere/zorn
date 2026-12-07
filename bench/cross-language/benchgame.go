// Matched single-threaded Benchmarks Game kernels and timing adapter.
package main

import (
    "encoding/json"
    "fmt"
    "math"
    "os"
    "strconv"
    "time"
)

func fannkuch(n int) uint64 {
    var perm, work, count [12]int
    for i := 0; i < n; i++ { perm[i] = i }
    r, maximum, sum, positive := n, 0, 0, true
    for {
        for r > 1 { count[r-1] = r; r-- }
        copy(work[:n], perm[:n])
        flips := 0
        for work[0] != 0 {
            for l, h := 0, work[0]; l < h; l, h = l+1, h-1 { work[l], work[h] = work[h], work[l] }
            flips++
        }
        if flips > maximum { maximum = flips }
        if positive { sum += flips } else { sum -= flips }
        for {
            if r == n { return uint64((sum+1)*128 + maximum) }
            first := perm[0]
            for i := 0; i < r; i++ { perm[i] = perm[i+1] }
            perm[r] = first
            count[r]--
            if count[r] != 0 { break }
            r++
        }
        positive = !positive
    }
}

func product(src, dst []float64, transpose bool) {
    n := len(src)
    for i := 0; i < n; i++ {
        sum := 0.0
        for j := 0; j < n; j++ {
            k := i+j
            d := k*(k+1)/2 + i + 1
            if transpose { d = k*(k+1)/2 + j + 1 }
            sum += src[j] / float64(d)
        }
        dst[i] = sum
    }
}

func spectral(n int) uint64 {
    u, v, tmp := make([]float64,n), make([]float64,n), make([]float64,n)
    for i := range u { u[i] = 1 }
    for i := 0; i < 10; i++ {
        product(u,tmp,false); product(tmp,v,true); product(v,tmp,false); product(tmp,u,true)
    }
    uv, vv := 0.0, 0.0
    for i := 0; i < n; i++ { uv += float64(u[i]*v[i]); vv += float64(v[i]*v[i]) }
    return uint64(math.Sqrt(uv/vv)*1e9 + 0.5)
}

func main() {
    if len(os.Args) != 6 { panic("usage: benchgame WORKLOAD SIZE EXPECTED WARMUP SAMPLES") }
    n, err := strconv.Atoi(os.Args[2]); if err != nil { panic(err) }
    expected, err := strconv.ParseUint(os.Args[3], 10, 64); if err != nil { panic(err) }
    warmup, err := strconv.Atoi(os.Args[4]); if err != nil { panic(err) }
    samples, err := strconv.Atoi(os.Args[5]); if err != nil { panic(err) }
    var kernel func(int) uint64
    switch os.Args[1] {
    case "fannkuch": if n < 1 || n > 12 { panic("invalid size") }; kernel = fannkuch
    case "spectral": if n < 1 || n > 5500 { panic("invalid size") }; kernel = spectral
    default: panic("invalid workload")
    }
    if warmup < 0 || samples < 1 { panic("invalid counts") }
    times := make([]int64,0,samples)
    var result uint64
    for i := -warmup; i < samples; i++ {
        start := time.Now(); result = kernel(n); elapsed := time.Since(start).Nanoseconds()
        if result != expected { panic(fmt.Sprintf("oracle mismatch: got %d expected %d", result, expected)) }
        if i >= 0 { times = append(times,elapsed) }
    }
    json.NewEncoder(os.Stdout).Encode(map[string]any{"result": result, "ns_per_step": times})
}
