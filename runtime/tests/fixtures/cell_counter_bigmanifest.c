/* Counter v1 whose embedded manifest is larger than one request line (1 MiB):
 * inspect must still return it in full (DESIGN.md §6, §8.2). A string literal
 * that long is not portable C, so the manifest is assembled on the first call
 * of zorn_cell_describe from the regular counter manifest plus a padding member. */
#include "zorn_rt.h"

#define FIXTURE_COUNTER
#define COUNTER_IR IR_C1
/* The fixture's own describe function becomes a hidden helper. */
#define zorn_cell_describe counter_describe_regular
#include "cell_fixture.h"
#undef zorn_cell_describe

enum { BIG_PAD = 3 * 512 * 1024 }; /* 1.5 MiB of 'x' in "padding" */
static const char big_tail[] = ",\"padding\":\"";
static char big_manifest[sizeof(counter_manifest) + sizeof(big_tail) + BIG_PAD + 2];
static zorn_cell_descriptor_t big_descriptor;

const zorn_cell_descriptor_t *zorn_cell_describe(void)
{
    if (!big_descriptor.manifest_json) {
        char *p = big_manifest;
        size_t head = sizeof(counter_manifest) - 2; /* without the closing brace and NUL */
        __builtin_memcpy(p, counter_manifest, head);
        p += head;
        __builtin_memcpy(p, big_tail, sizeof(big_tail) - 1);
        p += sizeof(big_tail) - 1;
        __builtin_memset(p, 'x', BIG_PAD);
        p += BIG_PAD;
        __builtin_memcpy(p, "\"}", 3);
        big_descriptor = *counter_describe_regular();
        big_descriptor.manifest_json = big_manifest;
    }
    return &big_descriptor;
}
