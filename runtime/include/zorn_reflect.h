#ifndef ZORN_REFLECT_H
#define ZORN_REFLECT_H

#include "zorn_json.h"
#include "zorn_mem.h"

/* Input type tables describe verified native layouts. Pointers/buffers must be
 * readable; post-signal structural validation cannot prove native addresses safe. */
typedef struct zorn_reflect_options {
    size_t offset, limit, depth;
    bool unpaged;
} zorn_reflect_options_t;
#define ZORN_REFLECT_DEFAULTS ((zorn_reflect_options_t){.limit = 64, .depth = SIZE_MAX})
#define ZORN_REFLECT_UNPAGED ((zorn_reflect_options_t){.depth = SIZE_MAX, .unpaged = true})

typedef struct zorn_reflect_page {
    bool truncated, has_total;
    size_t total;
} zorn_reflect_page_t;

bool zorn_reflect_write(const zorn_type_desc_t *types, uint32_t type, const void *ptr,
                      const zorn_reflect_options_t *opts, zorn_json_t *json, zorn_reflect_page_t *page);

/* segment borrows bytes from path; fields borrows the valid choices from the
 * descriptor for an unknown field. bound is the length for index errors. */
typedef struct zorn_path_error {
    const char *code, *reason, *segment;
    size_t segment_len, bound;
    const zorn_field_desc_t *fields;
    uint32_t field_count;
} zorn_path_error_t;
bool zorn_reflect_resolve(const zorn_type_desc_t *types, uint32_t type_count, uint32_t root_type,
                        const void *root, const char *path, uint32_t *type_out,
                        const void **ptr_out, zorn_path_error_t *error);

typedef bool (*zorn_arena_visitor)(const zorn_arena_t *arena, uint32_t elem, void *user);
bool zorn_reflect_walk_arenas(const zorn_type_desc_t *types, uint32_t type, const void *ptr,
                            zorn_arena_visitor visit, void *user);
/* Visit owned buffers, using the bytes visitor for both Bytes and Seq storage.
 * For Seq, its len/cap count elements, not bytes. A NULL visitor skips that kind. */
typedef bool (*zorn_bytes_visitor)(const zorn_bytes_t *bytes, void *user);
bool zorn_reflect_walk_owned(const zorn_type_desc_t *types, uint32_t type, const void *ptr,
                           zorn_arena_visitor arena, zorn_bytes_visitor bytes, void *user);
/* On failure discard dst and its candidate domain. src is never modified. */
bool zorn_reflect_clone(const zorn_type_desc_t *types, uint32_t type, const void *src,
                      void *dst, zorn_domain_t *dst_domain);
bool zorn_reflect_validate(const zorn_type_desc_t *types, uint32_t type, const void *ptr,
                         const char **reason);

/* Load-time structural check of a descriptor's type table: known kinds, valid
 * buffer, payload-enum and sequence layouts, and acyclic graphs for the latter two.
 * Returns NULL, or the problem with the offending type index in *index_out. */
const char *zorn_reflect_types_problem(const zorn_type_desc_t *types, uint32_t type_count,
                                     uint32_t *index_out);

#endif
