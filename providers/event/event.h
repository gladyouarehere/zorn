#ifndef ZORN_EVENT_PROVIDER_H
#define ZORN_EVENT_PROVIDER_H

#include "zorn_rt.h"

zorn_handle_t zorn_event_open(zorn_ctx_t *ctx);
int64_t zorn_event_add(zorn_ctx_t *ctx, zorn_handle_t h, uint64_t value);
int64_t zorn_event_take(zorn_ctx_t *ctx, zorn_handle_t h);
bool zorn_event_close(zorn_ctx_t *ctx, zorn_handle_t h);

#endif
