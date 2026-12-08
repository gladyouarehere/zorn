/* Link-time probe used only in the untimed List memory run. */
#define _XOPEN_SOURCE 700
#include "zorn_mem.h"

static size_t peak;
void *__real_zorn_domain_alloc(zorn_domain_t *, size_t, size_t);
void *__wrap_zorn_domain_alloc(zorn_domain_t *domain, size_t size, size_t align)
{
    void *result = __real_zorn_domain_alloc(domain, size, align);
    size_t bytes = zorn_domain_bytes(domain);
    if (bytes > peak) peak = bytes;
    return result;
}
size_t zorn_bench_peak_domain_bytes(void) { return peak; }
