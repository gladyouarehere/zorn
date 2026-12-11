#ifndef ZORN_HOST_BASE_H
#define ZORN_HOST_BASE_H

/* What zorn_ctx_t.host points to; private to the host and its providers. */
struct zorn_guard;
struct zorn_domain;

typedef struct zorn_ctx_host {
    struct zorn_guard *guard;
    struct zorn_domain *domain;
    void *user;
    struct zorn_resources *resources;
    /* The live host of this context, when a provider asks the trial seam. NULL on a
     * bare provider test context. Private layout, never part of the cell ABI. */
    void *trial;
} zorn_ctx_host_t;

#endif
