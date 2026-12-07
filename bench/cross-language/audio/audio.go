package main

import (
	"encoding/binary"
	"fmt"
	"os"
	"strconv"
	"time"
)

const samples = 256

type synth struct {
	carrier, modulator [16]int32
	z1, z2             [4]int32
	history            [2][64]int32
	taps               [64]int32
	head               int
	pcm                [samples]int16
}

func triangle(phase int32) int32 {
	if phase < 32768 {
		return phase - 16384
	}
	return 49151 - phase
}

func (s *synth) biquad(slot int, x, b0, feedback1, feedback2 int32) int32 {
	y := (b0*x + s.z1[slot]) >> 12
	s.z1[slot] = (2*b0)*x + feedback1*y + s.z2[slot]
	s.z2[slot] = b0*x - feedback2*y
	return y
}

func (s *synth) filter(channel int, input int32) int16 {
	first := s.biquad(channel, input, 320, 4352, 1536)
	delay := &s.history[channel]
	delay[s.head] = s.biquad(channel+2, first, 512, 3328, 1280)
	var sum int32
	for tap := range s.taps {
		sum += delay[(s.head+64-tap)&63] * s.taps[tap]
	}
	return int16(min(32767, max(-32768, sum>>11)))
}

func (s *synth) step() {
	for frame := 0; frame < samples/2; frame++ {
		var left, right int32
		for v := int32(0); v < 16; v++ {
			mod := (s.modulator[v] + 61 + 13*v) & 65535
			phase := (s.carrier[v] + 151 + 29*v + (triangle(mod) >> 10)) & 65535
			s.modulator[v], s.carrier[v] = mod, phase
			wave := (3*triangle(phase) + phase - 32768) >> 2
			left += wave * (16 - v)
			right += wave * (v + 1)
		}
		s.pcm[2*frame] = s.filter(0, left>>7)
		s.pcm[2*frame+1] = s.filter(1, right>>7)
		s.head = (s.head + 1) & 63
	}
}

func main() {
	warmup, err := strconv.Atoi(os.Args[1])
	if err != nil {
		panic(err)
	}
	buffers, err := strconv.Atoi(os.Args[2])
	if err != nil {
		panic(err)
	}
	var s synth
	for i := 0; i < 32; i++ {
		s.taps[i], s.taps[63-i] = int32(2*(i+1)), int32(2*(i+1))
	}
	ns := make([]int64, buffers)
	pcm := make([]int16, buffers*samples)
	for i := 0; i < warmup; i++ {
		s.step()
	}
	start := time.Now()
	for i := range ns {
		before := time.Now()
		s.step()
		ns[i] = time.Since(before).Nanoseconds()
		copy(pcm[i*samples:], s.pcm[:])
	}
	elapsed := time.Since(start).Nanoseconds()
	out, err := os.Create(os.Args[3])
	if err != nil {
		panic(err)
	}
	if err = binary.Write(out, binary.LittleEndian, pcm); err != nil {
		panic(err)
	}
	if err = out.Close(); err != nil {
		panic(err)
	}
	fmt.Println(elapsed)
	for _, duration := range ns {
		fmt.Println(duration)
	}
}
