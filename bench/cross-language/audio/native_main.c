#include "measure.h"
#include <stddef.h>

void dsp_init(void);
const int16_t *dsp_step(void);

static const int16_t *step(void *context)
{
    (void)context;
    return dsp_step();
}

int main(int argc, char **argv)
{
    if (argc != 4) return 2;
    dsp_init();
    return audio_measure(argv + 1, step, NULL);
}
