#ifndef ZORN_MEM_H
#define ZORN_MEM_H

#include "zorn_rt.h"

/* A domain is used by one thread at a time. Quotas count live payload bytes;
 * zero quota is unlimited. Free/realloc accept NULL or a block of this domain. */
typedef struct zorn_domain zorn_domain_t;

zorn_domain_t *zorn_domain_create(size_t quota_bytes);
void zorn_domain_destroy(zorn_domain_t *domain);
void *zorn_domain_alloc(zorn_domain_t *domain, size_t size, size_t align);
void *zorn_domain_realloc(zorn_domain_t *domain, void *ptr, size_t size, size_t align);
void zorn_domain_free(zorn_domain_t *domain, void *ptr);
size_t zorn_domain_quota(const zorn_domain_t *domain); /* SIZE_MAX for unlimited */
/* Set the quota (0: unlimited), or leave it unchanged if live bytes exceed it. */
bool zorn_domain_set_quota(zorn_domain_t *domain, size_t quota_bytes);
size_t zorn_domain_bytes(const zorn_domain_t *domain);
size_t zorn_domain_count(const zorn_domain_t *domain);
/* Between invocations, keep the state blocks before releasing the rest.
 * Without check_owner, ptr must be NULL or a payload of this domain. */
void zorn_domain_keep_block(zorn_domain_t *domain, const void *ptr, bool check_owner);
size_t zorn_domain_release_unkept(zorn_domain_t *domain);

/* Element sizes and natural alignments are supplied by the verified layout.
 * Growth stages both new buffers before releasing either old buffer. */
void zorn_arena_init_in(zorn_arena_t *arena, uint32_t elem_size, uint32_t elem_align);
bool zorn_arena_alloc_in(zorn_domain_t *domain, zorn_arena_t *arena, const void *elem,
                       uint32_t elem_size, zorn_handle_t *out);
bool zorn_arena_free_in(zorn_arena_t *arena, zorn_handle_t handle);
void zorn_arena_destroy_in(zorn_domain_t *domain, zorn_arena_t *arena);
/* dst owns no buffers on entry and is unchanged on failure. */
bool zorn_arena_clone_in(zorn_domain_t *dst_domain, const zorn_arena_t *src, zorn_arena_t *dst);
bool zorn_arena_clone_shape_in(zorn_domain_t *dst_domain, const zorn_arena_t *src, zorn_arena_t *dst,
                             uint32_t elem_size, uint32_t elem_align);

/* A62 byte buffers. Growth reallocates within the domain; a failed growth leaves the
 * buffer and its contents unchanged. Capacity grows 0, 16, 32, ... and saturates
 * at ZORN_BYTES_MAX; growth fails when len is already ZORN_BYTES_MAX. */
bool zorn_bytes_grow_in(zorn_domain_t *domain, zorn_bytes_t *bytes);
/* Allocate exactly cap bytes for an empty buffer (cap 0 allocates nothing). */
bool zorn_bytes_reserve_exact_in(zorn_domain_t *domain, zorn_bytes_t *bytes, uint32_t cap);
void zorn_bytes_destroy_in(zorn_domain_t *domain, zorn_bytes_t *bytes);
/* dst owns no buffer on entry and is unchanged on failure. The copy's capacity is len. */
bool zorn_bytes_clone_in(zorn_domain_t *dst_domain, const zorn_bytes_t *src, zorn_bytes_t *dst);

/* Same growth schedule as Bytes; size is the stride of the verified element layout.
 * Append returns an uninitialized slot, or NULL without changing the sequence.
 * Remove moves into distinct storage and fails without changes for an invalid index. */
void *zorn_seq_append_in(zorn_domain_t *domain, zorn_seq_t *seq, size_t size);
bool zorn_seq_remove_in(zorn_seq_t *seq, size_t index, size_t size, void *out);

#endif
