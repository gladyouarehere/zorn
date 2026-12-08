struct AudioState {
    carrier: [i32; 16],
    modulator: [i32; 16],
    z1: [i32; 4],
    z2: [i32; 4],
    history: [i32; 128],
    taps: [i32; 64],
    head: usize,
    pcm: [i16; 256],
}

cell audio {
    state: AudioState;
    caps: [];
}

fn audio.init() -> AudioState {
    let mut taps: [i32; 64] = [0i32; 64];
    for i in 0i32..32i32 {
        let weight = 2 * (i + 1);
        taps[cast<usize>(i)] = weight;
        taps[cast<usize>(63 - i)] = weight;
    }
    return AudioState {
        carrier: [0i32; 16], modulator: [0i32; 16], z1: [0i32; 4], z2: [0i32; 4],
        history: [0i32; 128], taps: taps, head: 0, pcm: [0i16; 256],
    };
}

fn triangle(phase: i32) -> i32 {
    if phase < 32768 { return phase - 16384; }
    return 49151 - phase;
}

fn biquad(inout s: AudioState, slot: usize, x: i32, b0: i32, feedback1: i32, feedback2: i32) -> i32 {
    let y = (b0 * x + s.z1[slot]) >> 12;
    s.z1[slot] = (2 * b0) * x + feedback1 * y + s.z2[slot];
    s.z2[slot] = b0 * x - feedback2 * y;
    return y;
}

fn filter(inout s: AudioState, channel: usize, input: i32) -> i16 {
    let first = biquad(inout s, channel, input, 320, 4352, 1536);
    let filtered = biquad(inout s, channel + 2, first, 512, 3328, 1280);
    let base = channel * 64;
    let head = s.head;
    s.history[base + head] = filtered;
    let mut sum: i32 = 0;
    for tap in 0usize..64usize {
        let lag = (head + 64 - tap) & 63;
        sum = sum + s.history[base + lag] * s.taps[tap];
    }
    let sample = sum >> 11;
    if sample < -32768 { return -32768; }
    if sample > 32767 { return 32767; }
    return cast<i16>(sample);
}

fn audio.step(inout s: AudioState, _dt: f64) -> void {
    for frame in 0usize..128usize {
        let mut left: i32 = 0;
        let mut right: i32 = 0;
        for voice in 0i32..16i32 {
            let v = cast<usize>(voice);
            let mod = (s.modulator[v] + 61 + 13 * voice) & 65535;
            let phase = (s.carrier[v] + 151 + 29 * voice + (triangle(mod) >> 10)) & 65535;
            s.modulator[v] = mod;
            s.carrier[v] = phase;
            let wave = (3 * triangle(phase) + phase - 32768) >> 2;
            left = left + wave * (16 - voice);
            right = right + wave * (voice + 1);
        }
        let l = filter(inout s, 0, left >> 7);
        let r = filter(inout s, 1, right >> 7);
        s.pcm[2 * frame] = l;
        s.pcm[2 * frame + 1] = r;
        s.head = (s.head + 1) & 63;
    }
}
