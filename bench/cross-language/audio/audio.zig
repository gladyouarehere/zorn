// The C driver supplies the same in-process timer as the C and C++ runs.
var carrier: [16]i32 = @splat(0);
var modulator: [16]i32 = @splat(0);
var z1: [4]i32 = @splat(0);
var z2: [4]i32 = @splat(0);
var history: [2][64]i32 = @splat(@splat(0));
var taps: [64]i32 = undefined;
var head: usize = 0;
var pcm: [256]i16 = undefined;

export fn dsp_init() void {
    for (0..32) |i| {
        const weight = 2 * (@as(i32, @intCast(i)) + 1);
        taps[i] = weight;
        taps[63 - i] = weight;
    }
}

fn triangle(phase: i32) i32 {
    return if (phase < 32768) phase - 16384 else 49151 - phase;
}

fn biquad(slot: usize, x: i32, b0: i32, feedback1: i32, feedback2: i32) i32 {
    const y = (b0 * x + z1[slot]) >> 12;
    z1[slot] = (2 * b0) * x + feedback1 * y + z2[slot];
    z2[slot] = b0 * x - feedback2 * y;
    return y;
}

fn filter(channel: usize, input: i32) i16 {
    const first = biquad(channel, input, 320, 4352, 1536);
    history[channel][head] = biquad(channel + 2, first, 512, 3328, 1280);
    var sum: i32 = 0;
    for (taps, 0..) |weight, tap| sum += history[channel][(head + 64 - tap) & 63] * weight;
    return @intCast(@min(32767, @max(-32768, sum >> 11)));
}

export fn dsp_step() [*]const i16 {
    for (0..128) |frame| {
        var left: i32 = 0;
        var right: i32 = 0;
        for (0..16) |voice| {
            const v: i32 = @intCast(voice);
            const mod = (modulator[voice] + 61 + 13 * v) & 65535;
            const phase = (carrier[voice] + 151 + 29 * v + (triangle(mod) >> 10)) & 65535;
            modulator[voice] = mod;
            carrier[voice] = phase;
            const wave = (3 * triangle(phase) + phase - 32768) >> 2;
            left += wave * (16 - v);
            right += wave * (v + 1);
        }
        pcm[2 * frame] = filter(0, left >> 7);
        pcm[2 * frame + 1] = filter(1, right >> 7);
        head = (head + 1) & 63;
    }
    return &pcm;
}
