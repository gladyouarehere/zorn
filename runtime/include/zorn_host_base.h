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
} zorn_ctx_host_t;

#endif
