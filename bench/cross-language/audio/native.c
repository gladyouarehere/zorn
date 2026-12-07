/* Compile the same scalar algorithm as both C17 and C++17. */
#include "measure.h"

#ifdef __cplusplus
static_assert((-2 >> 1) == -1, "arithmetic signed right shift required");
extern "C" {
#else
_Static_assert((-2 >> 1) == -1, "arithmetic signed right shift required");
#endif

static int32_t carrier[16], modulator[16], z1[4], z2[4];
static int32_t history[128], taps[64];
static unsigned head;
static int16_t pcm[AUDIO_SAMPLES];

void dsp_init(void)
{
    for (int i = 0; i < 32; ++i) taps[63 - i] = taps[i] = 2 * (i + 1);
}

static int32_t triangle(int32_t phase)
{
    return phase < 32768 ? phase - 16384 : 49151 - phase;
}

static int32_t biquad(unsigned slot, int32_t x, int32_t b0, int32_t feedback1, int32_t feedback2)
{
    int32_t y = (b0 * x + z1[slot]) >> 12;
    z1[slot] = (2 * b0) * x + feedback1 * y + z2[slot];
    z2[slot] = b0 * x - feedback2 * y;
    return y;
}

static int16_t filter(unsigned channel, int32_t input)
{
    int32_t first = biquad(channel, input, 320, 4352, 1536);
    int32_t *delay = history + channel * 64;
    delay[head] = biquad(channel + 2, first, 512, 3328, 1280);
    int32_t sum = 0;
    for (unsigned tap = 0; tap < 64; ++tap) sum += delay[(head + 64 - tap) & 63] * taps[tap];
    int32_t sample = sum >> 11;
    if (sample < -32768) return -32768;
    if (sample > 32767) return 32767;
    return (int16_t)sample;
}

const int16_t *dsp_step(void)
{
    for (unsigned frame = 0; frame < AUDIO_FRAMES; ++frame) {
        int32_t left = 0, right = 0;
        for (int32_t v = 0; v < 16; ++v) {
            int32_t mod = (modulator[v] + 61 + 13 * v) & 65535;
            int32_t phase = (carrier[v] + 151 + 29 * v + (triangle(mod) >> 10)) & 65535;
            modulator[v] = mod;
            carrier[v] = phase;
            int32_t wave = (3 * triangle(phase) + phase - 32768) >> 2;
            left += wave * (16 - v);
            right += wave * (v + 1);
        }
        pcm[2 * frame] = filter(0, left >> 7);
        pcm[2 * frame + 1] = filter(1, right >> 7);
        head = (head + 1) & 63;
    }
    return pcm;
}

#ifdef __cplusplus
}
#endif
