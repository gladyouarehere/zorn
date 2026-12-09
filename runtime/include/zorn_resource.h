#ifndef ZORN_RESOURCE_H
#define ZORN_RESOURCE_H

#include "zorn_rt.h"
#include "zorn_native.h"

#include <poll.h>
#include <sys/stat.h>
#ifdef __linux__
#include <sys/socket.h>
#include <sys/uio.h>
#endif

/* Private host/provider contract. A provider owns a capability and one nonzero
 * kind per nominal handle type. The fd never crosses the import boundary. */
enum {
    ZORN_RESOURCE_EVENT = 1, ZORN_RESOURCE_TCP_LISTENER, ZORN_RESOURCE_TCP_STREAM,
    ZORN_RESOURCE_FILE_DIR, ZORN_RESOURCE_FILE, ZORN_RESOURCE_PROCESS,
    ZORN_RESOURCE_LIMIT = 256, ZORN_POLL_LIMIT = 256
};
#define ZORN_RESOURCE_INDEX_BASE UINT32_C(0x80000000)

typedef struct {
    unsigned kind; /* zero is free; generation survives release */
    uint32_t gen;
    int fd;
    int aux_fd; /* provider-private storage beside fd, or -1 */
    int accept_error, saved_accept_error;
    int process_fds[3], process_status;
    bool process_ready;
    bool born, closing, stdin_closing;
} zorn_resource_slot_t;

typedef struct {
    uint64_t id, deadline_ns;
    zorn_handle_t handle;
    unsigned kind; /* zero is a timer */
    short events;
    bool ready;
} zorn_poll_entry_t;

typedef struct {
    zorn_poll_entry_t entries[ZORN_POLL_LIMIT];
    uint64_t wait_deadline_ns;
    int error;
    bool waiting;
} zorn_poll_state_t;

typedef struct zorn_resources {
    zorn_resource_slot_t slots[ZORN_RESOURCE_LIMIT];
    unsigned high;
    zorn_poll_state_t poll, saved_poll;
    union {
        struct pollfd poll_scratch[ZORN_POLL_LIMIT];
#ifdef __linux__
        struct {
            struct msghdr msg;
            struct iovec vec;
            _Alignas(struct cmsghdr) unsigned char control[CMSG_SPACE(3 * sizeof(int))];
            int32_t result;
        } process_scratch;
#endif
    };
    char file_names[2][256];
    unsigned char file_entry[280];
    struct stat file_stat;
    bool trial, process_forbidden;
} zorn_resources_t;

/* Transfers fd even if no slot is available. The zero handle denotes failure.
 * Lookup borrows the fd until close; providers may not cache or export it. */
zorn_handle_t zorn_resource_adopt(zorn_ctx_t *ctx, unsigned kind, int fd);
int zorn_resource_fd(zorn_ctx_t *ctx, unsigned kind, zorn_handle_t h);
/* Like adopt, and also transfers aux, a second provider-private descriptor
 * (aux < 0 for none). The slot closes both exactly once, whenever it releases
 * fd: close, commit of a trial close, rollback of a trial adopt or teardown. */
zorn_handle_t zorn_resource_adopt_aux(zorn_ctx_t *ctx, unsigned kind, int fd, int aux);
int zorn_resource_aux_fd(zorn_ctx_t *ctx, unsigned kind, zorn_handle_t h);
bool zorn_resource_close(zorn_ctx_t *ctx, unsigned kind, zorn_handle_t h);

/* One serialized probation or exec at a time. */
void zorn_resources_begin(zorn_resources_t *table);
void zorn_resources_finish(zorn_resources_t *table, bool commit);
void zorn_resources_destroy(zorn_resources_t *table);

/* Poll registrations are one-shot and belong to this resource table. Providers
 * supply their own kind and readable/writable interest; no fd reaches a cell. */
int64_t zorn_resources_poll_watch(zorn_ctx_t *ctx, unsigned kind, zorn_handle_t handle,
                                uint64_t id, short events);
int64_t zorn_resources_poll_timer(zorn_ctx_t *ctx, uint64_t id, uint32_t ms, uint64_t now);
bool zorn_resources_poll_cancel(zorn_ctx_t *ctx, uint64_t id);
int64_t zorn_resources_poll_next(zorn_ctx_t *ctx, uint64_t now);
void zorn_resources_poll_wait(zorn_ctx_t *ctx, uint32_t ms, uint64_t now);
int zorn_resources_poll_collect(zorn_resources_t *table, uint64_t now);
size_t zorn_resources_poll_fds(zorn_resources_t *table, struct pollfd *fds, uint64_t *deadline);

/* ZORN_SERVICE: native-service closure functions call this check. GCC inlines
 * only between functions with matching sanitizer attributes, so a plain inline
 * helper would be emitted out of line, instrumented, into the closure of a
 * sanitizer host, where check.py cannot bound its ASan stack frame. */
ZORN_SERVICE static inline bool zorn_resource_token(zorn_handle_t h)
{
    return h.index - ZORN_RESOURCE_INDEX_BASE < ZORN_RESOURCE_LIMIT && h.gen && !(h.gen & 1u);
}

#endif
