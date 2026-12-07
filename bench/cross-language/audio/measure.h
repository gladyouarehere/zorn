#ifndef AUDIO_MEASURE_H
#define AUDIO_MEASURE_H

#include <stdint.h>

enum { AUDIO_FRAMES = 128, AUDIO_SAMPLES = 2 * AUDIO_FRAMES };

typedef const int16_t *(*audio_callback)(void *context);
int audio_measure(char **args, audio_callback step, void *context);

#endif
