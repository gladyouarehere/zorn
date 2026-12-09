#ifndef ZORN_CALLBACK_H
#define ZORN_CALLBACK_H

#include <stdint.h>

#define ZORN_CALLBACK_ABI_VERSION 1u

/* The adapter retains this interface and its tokens for the process lifetime.
 * Zero means success; a nonzero result must not be used as a callback value. */
typedef struct zorn_callback_host {
    uint32_t abi_version, size;
    void *user;
    int (*bind)(void *user, const char *name, const char *sig, void **token);
    int (*call)(void *token, const void *const *args, void *result);
} zorn_callback_host_t;

#endif
