"""Integer reference for the audio stream, using direct-form I and a delay deque."""

from collections import deque
from hashlib import sha256
from struct import Struct

SAMPLE_RATE = 48_000
FRAMES = 128
CHANNELS = 2
SAMPLE_BYTES = 2
BUFFER_BYTES = FRAMES * CHANNELS * SAMPLE_BYTES
VOICES = 16
TAPS = 64
WEIGHTS = tuple(2 * min(i + 1, TAPS - i) for i in range(TAPS))
STEREO_FRAME = Struct("<hh")


class Biquad:
    def __init__(self, b, a):
        self.b = b
        self.a = a
        self.x1 = self.x2 = self.y1 = self.y2 = 0

    def __call__(self, x):
        # The previous outputs are already quantized, as in the timed ports.
        b0, b1, b2 = self.b
        a1, a2 = self.a
        y = (b0*x + b1*self.x1 + b2*self.x2 - a1*self.y1 - a2*self.y2) // 4096
        self.x2, self.x1 = self.x1, x
        self.y2, self.y1 = self.y1, y
        return y


class Channel:
    def __init__(self):
        self.first = Biquad((320, 640, 320), (-4352, 1536))
        self.second = Biquad((512, 1024, 512), (-3328, 1280))
        self.delay = deque([0] * TAPS, maxlen=TAPS)

    def push(self, x):
        self.delay.appendleft(self.second(self.first(x)))

    def pcm(self):
        value = sum(weight * sample for weight, sample in zip(WEIGHTS, self.delay)) // 2048
        return min(32767, max(-32768, value))


def triangle(phase):
    return min(phase, 65535 - phase) - 16384


def pcm_sha256(warmup, buffers):
    """Hash the signed little-endian L/R frames following a continuous warmup."""
    digest = sha256()
    phases = [0] * VOICES
    voices = [(151 + 29*v, 61 + 13*v, 16 - v, v + 1) for v in range(VOICES)]
    left, right = Channel(), Channel()
    warmup_frames = warmup * FRAMES
    for frame in range(1, warmup_frames + buffers * FRAMES + 1):
        left_mix = right_mix = 0
        for v, (carrier_step, mod_step, pan_left, pan_right) in enumerate(voices):
            # Derive modulator phase directly from the absolute sample index.
            modulation = triangle(frame * mod_step % 65536) // 1024
            phase = (phases[v] + carrier_step + modulation) % 65536
            phases[v] = phase
            sample = (3 * triangle(phase) + phase - 32768) // 4
            left_mix += sample * pan_left
            right_mix += sample * pan_right
        left.push(left_mix // 128)
        right.push(right_mix // 128)
        if frame > warmup_frames:
            digest.update(STEREO_FRAME.pack(left.pcm(), right.pcm()))
    return digest.hexdigest()
