'use strict';

const fs = require('node:fs');
const { performance } = require('node:perf_hooks');
const samples = 256;

function triangle(phase) {
    return phase < 32768 ? phase - 16384 : 49151 - phase;
}

class Synth {
    constructor() {
        this.carrier = new Int32Array(16);
        this.modulator = new Int32Array(16);
        this.z1 = new Int32Array(4);
        this.z2 = new Int32Array(4);
        this.history = [new Int32Array(64), new Int32Array(64)];
        this.head = 0;
        this.pcm = new Int16Array(samples);
        this.taps = new Int32Array(64);
        for (let i = 0; i < 32; i++) this.taps[63 - i] = this.taps[i] = 2 * (i + 1);
    }

    biquad(slot, x, b0, feedback1, feedback2) {
        const y = (b0 * x + this.z1[slot]) >> 12;
        this.z1[slot] = (2 * b0) * x + feedback1 * y + this.z2[slot];
        this.z2[slot] = b0 * x - feedback2 * y;
        return y;
    }

    filter(channel, input) {
        const first = this.biquad(channel, input, 320, 4352, 1536);
        const delay = this.history[channel];
        delay[this.head] = this.biquad(channel + 2, first, 512, 3328, 1280);
        let sum = 0;
        for (let tap = 0; tap < 64; tap++) sum += delay[(this.head + 64 - tap) & 63] * this.taps[tap];
        return Math.min(32767, Math.max(-32768, sum >> 11));
    }

    step() {
        for (let frame = 0; frame < samples / 2; frame++) {
            let left = 0, right = 0;
            for (let v = 0; v < 16; v++) {
                const mod = (this.modulator[v] + 61 + 13 * v) & 65535;
                const phase = (this.carrier[v] + 151 + 29 * v + (triangle(mod) >> 10)) & 65535;
                this.modulator[v] = mod;
                this.carrier[v] = phase;
                const wave = (3 * triangle(phase) + phase - 32768) >> 2;
                left += wave * (16 - v);
                right += wave * (v + 1);
            }
            this.pcm[2 * frame] = this.filter(0, left >> 7);
            this.pcm[2 * frame + 1] = this.filter(1, right >> 7);
            this.head = (this.head + 1) & 63;
        }
    }
}

const [warmup, buffers] = process.argv.slice(2, 4).map(Number);
const synth = new Synth();
const ns = new Float64Array(buffers);
const pcm = new Int16Array(buffers * samples);
for (let i = 0; i < warmup; i++) synth.step();
const start = performance.now();
for (let i = 0; i < buffers; i++) {
    const begin = performance.now();
    synth.step();
    ns[i] = Math.round((performance.now() - begin) * 1e6);
    pcm.set(synth.pcm, i * samples);
}
const elapsed = Math.round((performance.now() - start) * 1e6);
const output = Buffer.alloc(pcm.length * 2);
for (let i = 0; i < pcm.length; i++) output.writeInt16LE(pcm[i], 2 * i);
fs.writeFileSync(process.argv[4], output);
process.stdout.write(`${elapsed}\n${ns.join('\n')}\n`);
