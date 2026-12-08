#define _XOPEN_SOURCE 700
#include "zorn_mem.h"

#include <string.h>

/* The capacity schedule of DESIGN.md A62: 16, then doubling, saturating at the u32 limit. */
static uint32_t next_cap(uint32_t cap)
{
    if (!cap) return 16;
    return cap > ZORN_BYTES_MAX / 2 ? ZORN_BYTES_MAX : cap * 2;
}

bool zorn_bytes_grow_in(zorn_domain_t *d, zorn_bytes_t *b)
{
    if (b->len < b->cap) return true;
    if (b->len == ZORN_BYTES_MAX) return false;
    uint32_t cap = next_cap(b->cap);
    /* A failed reallocation leaves the old block and its quota charge unchanged. */
    uint8_t *data = zorn_domain_realloc(d, b->data, cap, 1);
    if (!data) return false;
    b->data = data;
    b->cap = cap;
    return true;
}

bool zorn_bytes_reserve_exact_in(zorn_domain_t *d, zorn_bytes_t *b, uint32_t cap)
{
    *b = (zorn_bytes_t){0};
    if (!cap) return true;
    uint8_t *data = zorn_domain_alloc(d, cap, 1);
    if (!data) return false;
    b->data = data;
    b->cap = cap;
    return true;
}

void zorn_bytes_destroy_in(zorn_domain_t *d, zorn_bytes_t *b)
{
    zorn_domain_free(d, b->data);
    *b = (zorn_bytes_t){0};
}

bool zorn_bytes_clone_in(zorn_domain_t *d, const zorn_bytes_t *src, zorn_bytes_t *dst)
{
    zorn_bytes_t copy;
    if (!zorn_bytes_reserve_exact_in(d, &copy, src->len)) return false;
    if (src->len) memcpy(copy.data, src->data, src->len);
    copy.len = src->len;
    *dst = copy;
    return true;
}

void *zorn_seq_append_in(zorn_domain_t *d, zorn_seq_t *s, size_t size)
{
    if (s->len == s->cap) {
        if (s->len == UINT32_MAX) return NULL;
        uint32_t cap = next_cap(s->cap);
        if (size > SIZE_MAX / cap) return NULL;
        /* Any natural alignment divides the stride, up to the domain's maximum. */
        size_t align = size & (0 - size);
        uint8_t *data = zorn_domain_realloc(d, s->data, cap * size, align < 64 ? align : 64);
        if (!data) return NULL;
        s->data = data;
        s->cap = cap;
    }
    return s->data + s->len++ * size;
}

bool zorn_seq_remove_in(zorn_seq_t *s, size_t i, size_t size, void *out)
{
    if (i >= s->len) return false;
    uint8_t *slot = s->data + i * size;
    memcpy(out, slot, size);
    if (i + 1 < s->len) memmove(slot, slot + size, (s->len - i - 1) * size);
    --s->len;
    return true;
}
