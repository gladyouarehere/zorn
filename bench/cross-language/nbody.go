// Port of Are We Fast Yet's NBody kernel (see AWFY-LICENSE.md).
package main

import (
	"encoding/json"
	"fmt"
	"math"
	"os"
	"strconv"
	"time"
)

type body struct {
	x, y, z, vx, vy, vz, mass float64
}

func initialSystem() [5]body {
	const pi float64 = 3.141592653589793
	const solarMass = 4.0 * pi * pi
	const daysPerYear = 365.24
	bodies := [5]body{
		{0, 0, 0, 0, 0, 0, 1},
		{4.84143144246472090, -1.16032004402742839, -1.03622044471123109e-1,
			1.66007664274403694e-3, 7.69901118419740425e-3, -6.90460016972063023e-5, 9.54791938424326609e-4},
		{8.34336671824457987, 4.12479856412430479, -4.03523417114321381e-1,
			-2.76742510726862411e-3, 4.99852801234917238e-3, 2.30417297573763929e-5, 2.85885980666130812e-4},
		{1.28943695621391310e1, -1.51111514016986312e1, -2.23307578892655734e-1,
			2.96460137564761618e-3, 2.37847173959480950e-3, -2.96589568540237556e-5, 4.36624404335156298e-5},
		{1.53796971148509165e1, -2.59193146099879641e1, 1.79258772950371181e-1,
			2.68067772490389322e-3, 1.62824170038242295e-3, -9.51592254519715870e-5, 5.15138902046611451e-5},
	}
	var px, py, pz float64
	// Go allows contraction unless an explicit conversion rounds the product.
	for i := range bodies {
		b := &bodies[i]
		b.vx *= daysPerYear
		b.vy *= daysPerYear
		b.vz *= daysPerYear
		b.mass *= solarMass
		px += float64(b.vx * b.mass)
		py += float64(b.vy * b.mass)
		pz += float64(b.vz * b.mass)
	}
	sun := &bodies[0]
	sun.vx = -(px / sun.mass)
	sun.vy = -(py / sun.mass)
	sun.vz = -(pz / sun.mass)
	return bodies
}

func normSquared(x, y, z float64) float64 {
	return float64(x*x) + float64(y*y) + float64(z*z)
}

func advance(bodies *[5]body, dt float64) {
	for i := range bodies {
		a := &bodies[i]
		for j := i + 1; j < len(bodies); j++ {
			b := &bodies[j]
			dx, dy, dz := a.x-b.x, a.y-b.y, a.z-b.z
			squared := normSquared(dx, dy, dz)
			magnitude := dt / (squared * math.Sqrt(squared))
			a.vx -= float64(dx * b.mass * magnitude)
			a.vy -= float64(dy * b.mass * magnitude)
			a.vz -= float64(dz * b.mass * magnitude)
			b.vx += float64(dx * a.mass * magnitude)
			b.vy += float64(dy * a.mass * magnitude)
			b.vz += float64(dz * a.mass * magnitude)
		}
	}
	for i := range bodies {
		b := &bodies[i]
		b.x += float64(dt * b.vx)
		b.y += float64(dt * b.vy)
		b.z += float64(dt * b.vz)
	}
}

func nbodyEnergy(steps int) float64 {
	bodies := initialSystem()
	for i := 0; i < steps; i++ {
		advance(&bodies, 0.01)
	}
	var energy float64
	for i, a := range bodies {
		energy += float64(0.5 * a.mass * normSquared(a.vx, a.vy, a.vz))
		for _, b := range bodies[i+1:] {
			dx, dy, dz := a.x-b.x, a.y-b.y, a.z-b.z
			energy -= (a.mass * b.mass) / math.Sqrt(normSquared(dx, dy, dz))
		}
	}
	return energy
}

func parseCount(arg string, minimum int) int {
	value, err := strconv.Atoi(arg)
	if err != nil || value < minimum {
		panic("invalid count: " + arg)
	}
	return value
}

func main() {
	if len(os.Args) != 6 {
		panic("usage: nbody-go STEPS EXPECTED TOLERANCE WARMUP SAMPLES")
	}
	steps := parseCount(os.Args[1], 1)
	expected, errExpected := strconv.ParseFloat(os.Args[2], 64)
	tolerance, errTolerance := strconv.ParseFloat(os.Args[3], 64)
	if errExpected != nil || errTolerance != nil || math.IsInf(expected, 0) || math.IsInf(tolerance, 0) || !(tolerance >= 0) {
		panic("invalid oracle")
	}
	check := func(energy float64) {
		if !(math.Abs(energy-expected) <= tolerance) {
			panic(fmt.Sprintf("NBody energy at %d steps: %.17g, expected %.17g", steps, energy, expected))
		}
	}
	warmup, samples := parseCount(os.Args[4], 0), parseCount(os.Args[5], 1)
	first := nbodyEnergy(steps)
	check(first)
	for i := 0; i < warmup; i++ {
		check(nbodyEnergy(steps))
	}
	last := first
	times := make([]int64, samples)
	for i := range times {
		start := time.Now()
		last = nbodyEnergy(steps)
		times[i] = time.Since(start).Nanoseconds()
		check(last)
	}
	report := struct {
		Result      float64 `json:"result"`
		ResultFinal float64 `json:"result_final"`
		Times       []int64 `json:"ns_per_batch"`
	}{first, last, times}
	if err := json.NewEncoder(os.Stdout).Encode(report); err != nil {
		panic(err)
	}
}
