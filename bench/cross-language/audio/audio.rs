use std::io::{self, Write};
use std::time::Instant;

const SAMPLES: usize = 256;

struct Synth {
    carrier: [i32; 16],
    modulator: [i32; 16],
    z1: [i32; 4],
    z2: [i32; 4],
    history: [[i32; 64]; 2],
    taps: [i32; 64],
    head: usize,
    pcm: [i16; SAMPLES],
}

fn triangle(phase: i32) -> i32 {
    if phase < 32768 {
        phase - 16384
    } else {
        49151 - phase
    }
}

impl Synth {
    fn new() -> Self {
        let mut taps = [0; 64];
        for i in 0..32 {
            let weight = 2 * (i as i32 + 1);
            taps[i] = weight;
            taps[63 - i] = weight;
        }
        Self {
            carrier: [0; 16],
            modulator: [0; 16],
            z1: [0; 4],
            z2: [0; 4],
            history: [[0; 64]; 2],
            taps,
            head: 0,
            pcm: [0; SAMPLES],
        }
    }

    fn biquad(&mut self, slot: usize, x: i32, b0: i32, feedback1: i32, feedback2: i32) -> i32 {
        let y = (b0 * x + self.z1[slot]) >> 12;
        self.z1[slot] = (2 * b0) * x + feedback1 * y + self.z2[slot];
        self.z2[slot] = b0 * x - feedback2 * y;
        y
    }

    fn filter(&mut self, channel: usize, input: i32) -> i16 {
        let first = self.biquad(channel, input, 320, 4352, 1536);
        self.history[channel][self.head] = self.biquad(channel + 2, first, 512, 3328, 1280);
        let mut sum = 0;
        for (tap, weight) in self.taps.iter().enumerate() {
            sum += self.history[channel][(self.head + 64 - tap) & 63] * weight;
        }
        (sum >> 11).clamp(-32768, 32767) as i16
    }

    fn step(&mut self) {
        for frame in 0..SAMPLES / 2 {
            let (mut left, mut right) = (0, 0);
            for voice in 0..16 {
                let v = voice as i32;
                let mod_phase = (self.modulator[voice] + 61 + 13 * v) & 65535;
                let phase =
                    (self.carrier[voice] + 151 + 29 * v + (triangle(mod_phase) >> 10)) & 65535;
                self.modulator[voice] = mod_phase;
                self.carrier[voice] = phase;
                let wave = (3 * triangle(phase) + phase - 32768) >> 2;
                left += wave * (16 - v);
                right += wave * (v + 1);
            }
            self.pcm[2 * frame] = self.filter(0, left >> 7);
            self.pcm[2 * frame + 1] = self.filter(1, right >> 7);
            self.head = (self.head + 1) & 63;
        }
    }
}

fn main() -> io::Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let warmup: usize = args[0].parse().expect("warmup count");
    let buffers: usize = args[1].parse().expect("buffer count");
    let mut synth = Synth::new();
    let mut ns = vec![0; buffers];
    let mut pcm = vec![0; buffers * SAMPLES];
    for _ in 0..warmup {
        synth.step();
    }
    let start = Instant::now();
    for (duration, target) in ns.iter_mut().zip(pcm.chunks_exact_mut(SAMPLES)) {
        let begin = Instant::now();
        synth.step();
        *duration = begin.elapsed().as_nanos();
        target.copy_from_slice(&synth.pcm);
    }
    let elapsed = start.elapsed().as_nanos();
    let mut output = io::BufWriter::new(std::fs::File::create(&args[2])?);
    for value in pcm {
        output.write_all(&value.to_le_bytes())?;
    }
    output.flush()?;
    let mut timings = io::BufWriter::new(io::stdout().lock());
    writeln!(timings, "{elapsed}")?;
    for duration in ns {
        writeln!(timings, "{duration}")?;
    }
    timings.flush()
}
