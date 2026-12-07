#ifndef AGENTLANG_RESOURCE_H
#define AGENTLANG_RESOURCE_H

#include "agentlang_rt.h"

#include <poll.h>
#include <sys/stat.h>
#ifdef __linux__
#include <sys/socket.h>
#include <sys/uio.h>
#endif

/* Private host/provider contract. A provider owns a capability and one nonzero
 * kind per nominal handle type. The fd never crosses the import boundary. */
enum {
    AL_RESOURCE_EVENT = 1, AL_RESOURCE_TCP_LISTENER, AL_RESOURCE_TCP_STREAM,
    AL_RESOURCE_FILE_DIR, AL_RESOURCE_FILE, AL_RESOURCE_PROCESS,
    AL_RESOURCE_LIMIT = 256, AL_POLL_LIMIT = 256
};
#define AL_RESOURCE_INDEX_BASE UINT32_C(0x80000000)

typedef struct {
    unsigned kind; /* zero is free; generation survives release */
    uint32_t gen;
    int fd;
    int aux_fd; /* provider-private storage beside fd, or -1 */
    int accept_error, saved_accept_error;
    int process_fds[3], process_status;
    bool process_ready;
    bool born, closing, stdin_closing;
} al_resource_slot_t;

typedef struct {
    uint64_t id, deadline_ns;
    al_handle_t handle;
    unsigned kind; /* zero is a timer */
    short events;
    bool ready;
} al_poll_entry_t;

typedef struct {
    al_poll_entry_t entries[AL_POLL_LIMIT];
    uint64_t wait_deadline_ns;
    int error;
    bool waiting;
} al_poll_state_t;

typedef struct al_resources {
    al_resource_slot_t slots[AL_RESOURCE_LIMIT];
    unsigned high;
    al_poll_state_t poll, saved_poll;
    union {
        struct pollfd poll_scratch[AL_POLL_LIMIT];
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
} al_resources_t;

/* Transfers fd even if no slot is available. The zero handle denotes failure.
 * Lookup borrows the fd until close; providers may not cache or export it. */
al_handle_t al_resource_adopt(al_ctx_t *ctx, unsigned kind, int fd);
int al_resource_fd(al_ctx_t *ctx, unsigned kind, al_handle_t h);
/* Like adopt, and also transfers aux, a second provider-private descriptor
 * (aux < 0 for none). The slot closes both exactly once, whenever it releases
 * fd: close, commit of a trial close, rollback of a trial adopt or teardown. */
al_handle_t al_resource_adopt_aux(al_ctx_t *ctx, unsigned kind, int fd, int aux);
int al_resource_aux_fd(al_ctx_t *ctx, unsigned kind, al_handle_t h);
bool al_resource_close(al_ctx_t *ctx, unsigned kind, al_handle_t h);

/* One serialized probation or exec at a time. */
void al_resources_begin(al_resources_t *table);
void al_resources_finish(al_resources_t *table, bool commit);
void al_resources_destroy(al_resources_t *table);

/* Poll registrations are one-shot and belong to this resource table. Providers
 * supply their own kind and readable/writable interest; no fd reaches a cell. */
int64_t al_resources_poll_watch(al_ctx_t *ctx, unsigned kind, al_handle_t handle,
                                uint64_t id, short events);
int64_t al_resources_poll_timer(al_ctx_t *ctx, uint64_t id, uint32_t ms, uint64_t now);
bool al_resources_poll_cancel(al_ctx_t *ctx, uint64_t id);
int64_t al_resources_poll_next(al_ctx_t *ctx, uint64_t now);
void al_resources_poll_wait(al_ctx_t *ctx, uint32_t ms, uint64_t now);
int al_resources_poll_collect(al_resources_t *table, uint64_t now);
size_t al_resources_poll_fds(al_resources_t *table, struct pollfd *fds, uint64_t *deadline);

static inline bool al_resource_token(al_handle_t h)
{
    return h.index - AL_RESOURCE_INDEX_BASE < AL_RESOURCE_LIMIT && h.gen && !(h.gen & 1u);
}

#endif
