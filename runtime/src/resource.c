#define _XOPEN_SOURCE 700
#include "agentlang_resource.h"
#include "agentlang_host_base.h"
#include "agentlang_native.h"

#include <errno.h>
#include <stdatomic.h>

#include <unistd.h>

AL_SERVICE static void drop_fd(int fd)
{
#ifdef __linux__
    (void)syscall(SYS_close, fd);
#else
    (void)close(fd);
#endif
}

AL_SERVICE static void release(al_resource_slot_t *s)
{
    if (s->kind == AL_RESOURCE_PROCESS)
        for (unsigned i = 0; i < 3; i++)
            if (s->process_fds[i] >= 0) drop_fd(s->process_fds[i]);
    drop_fd(s->fd);
    if (s->aux_fd >= 0) drop_fd(s->aux_fd);
    *s = (al_resource_slot_t){.gen = s->gen};
}

AL_SERVICE al_handle_t al_resource_adopt(al_ctx_t *ctx, unsigned kind, int fd)
{
    return al_resource_adopt_aux(ctx, kind, fd, -1);
}

AL_SERVICE al_handle_t al_resource_adopt_aux(al_ctx_t *ctx, unsigned kind, int fd, int aux)
{
    if (fd < 0) {
        if (aux >= 0) drop_fd(aux);
        return (al_handle_t){0};
    }
    al_resources_t *t = ((al_ctx_host_t *)ctx->host)->resources;
    for (unsigned i = 0; i < AL_RESOURCE_LIMIT; i++) {
        al_resource_slot_t *s = &t->slots[i];
        if (s->kind || s->gen == UINT32_MAX - 1) continue;
        *s = (al_resource_slot_t){.kind = kind, .gen = s->gen + 2, .fd = fd, .aux_fd = aux < 0 ? -1 : aux,
                                  .born = t->trial};
        if (kind == AL_RESOURCE_PROCESS)
            for (unsigned j = 0; j < 3; j++) s->process_fds[j] = -1;
        if (i == t->high) t->high++;
        return (al_handle_t){AL_RESOURCE_INDEX_BASE + i, s->gen};
    }
    drop_fd(fd);
    if (aux >= 0) drop_fd(aux);
    return (al_handle_t){0};
}

AL_SERVICE static al_resource_slot_t *lookup(al_resources_t *t, unsigned kind, al_handle_t h)
{
    unsigned i = h.index - AL_RESOURCE_INDEX_BASE;
    if (i >= t->high) return NULL;
    al_resource_slot_t *s = &t->slots[i];
    return s->kind == kind && s->gen == h.gen && !s->closing ? s : NULL;
}

AL_SERVICE int al_resource_fd(al_ctx_t *ctx, unsigned kind, al_handle_t h)
{
    al_resource_slot_t *s = lookup(((al_ctx_host_t *)ctx->host)->resources, kind, h);
    return s ? s->fd : -1;
}

AL_SERVICE int al_resource_aux_fd(al_ctx_t *ctx, unsigned kind, al_handle_t h)
{
    al_resource_slot_t *s = lookup(((al_ctx_host_t *)ctx->host)->resources, kind, h);
    return s ? s->aux_fd : -1;
}

AL_SERVICE bool al_resource_close(al_ctx_t *ctx, unsigned kind, al_handle_t h)
{
    al_resources_t *t = ((al_ctx_host_t *)ctx->host)->resources;
    al_resource_slot_t *s = lookup(t, kind, h);
    for (unsigned i = 0; i < AL_POLL_LIMIT; i++) {
        al_poll_entry_t *e = &t->poll.entries[i];
        if (e->id && e->kind == kind && e->handle.index == h.index && e->handle.gen == h.gen)
            e->id = 0;
    }
    if (!s) return false;
    if (t->trial && !s->born) s->closing = true;
    else release(s);
    return true;
}

AL_SERVICE static uint64_t deadline_after(uint64_t now, uint32_t ms)
{
    uint64_t delta = (uint64_t)ms * UINT64_C(1000000);
    return UINT64_MAX - now < delta ? UINT64_MAX : now + delta;
}

AL_SERVICE static int64_t poll_insert(al_resources_t *t, uint64_t id, unsigned kind,
                                      al_handle_t h, short events, uint64_t deadline)
{
    if (!id || id > INT64_MAX) return -EINVAL;
    al_poll_entry_t *empty = NULL;
    for (unsigned i = 0; i < AL_POLL_LIMIT; i++) {
        al_poll_entry_t *e = &t->poll.entries[i];
        if (e->id == id) return -EEXIST;
        if (!e->id && !empty) empty = e;
    }
    if (!empty) return -ENOSPC;
    empty->deadline_ns = deadline;
    empty->handle = h;
    empty->kind = kind;
    empty->events = events;
    empty->ready = false;
    atomic_signal_fence(memory_order_release);
    empty->id = id;
    return 0;
}

AL_SERVICE int64_t al_resources_poll_watch(al_ctx_t *ctx, unsigned kind, al_handle_t h,
                                           uint64_t id, short events)
{
    al_resources_t *t = ((al_ctx_host_t *)ctx->host)->resources;
    if (!id || id > INT64_MAX) return -EINVAL;
    if (!kind || !events || (events & ~(POLLIN | POLLOUT))) return -EINVAL;
    if (!lookup(t, kind, h)) return -EBADF;
    return poll_insert(t, id, kind, h, events, 0);
}

AL_SERVICE int64_t al_resources_poll_timer(al_ctx_t *ctx, uint64_t id, uint32_t ms, uint64_t now)
{
    al_resources_t *t = ((al_ctx_host_t *)ctx->host)->resources;
    return poll_insert(t, id, 0, (al_handle_t){0}, 0, deadline_after(now, ms));
}

AL_SERVICE bool al_resources_poll_cancel(al_ctx_t *ctx, uint64_t id)
{
    al_resources_t *t = ((al_ctx_host_t *)ctx->host)->resources;
    if (!id) return false;
    for (unsigned i = 0; i < AL_POLL_LIMIT; i++) {
        al_poll_entry_t *e = &t->poll.entries[i];
        if (e->id == id) {
            e->id = 0;
            return true;
        }
    }
    return false;
}

AL_SERVICE void al_resources_poll_wait(al_ctx_t *ctx, uint32_t ms, uint64_t now)
{
    al_poll_state_t *p = &((al_ctx_host_t *)ctx->host)->resources->poll;
    p->wait_deadline_ns = deadline_after(now, ms);
    p->waiting = true;
}

AL_SERVICE int al_resources_poll_collect(al_resources_t *t, uint64_t now)
{
    struct pollfd *fds = t->poll_scratch;
    bool have_fds = false;
    int ready = 0;
    if (t->poll.error) return -t->poll.error;
    for (unsigned i = 0; i < AL_POLL_LIMIT; i++) {
        al_poll_entry_t *e = &t->poll.entries[i];
        fds[i] = (struct pollfd){.fd = -1};
        if (!e->id) continue;
        if (e->kind && !lookup(t, e->kind, e->handle)) {
            e->id = 0;
            continue;
        }
        if (!e->kind && now >= e->deadline_ns) e->ready = true;
        if (e->ready) {
            ready++;
        } else if (e->kind) {
            fds[i].fd = lookup(t, e->kind, e->handle)->fd;
            fds[i].events = e->events;
            have_fds = true;
        }
    }
    if (have_fds) {
#ifdef __linux__
        long n = syscall(SYS_poll, fds, AL_POLL_LIMIT, 0);
#else
        int n = poll(fds, AL_POLL_LIMIT, 0);
#endif
        if (n < 0) {
            int error = errno;
            if (error != EINTR) t->poll.error = error;
            return -error;
        }
        if (n) {
            for (unsigned i = 0; i < AL_POLL_LIMIT; i++) {
                if (fds[i].revents) {
                    t->poll.entries[i].ready = true;
                    ready++;
                }
            }
        }
    }
    return ready;
}

AL_SERVICE int64_t al_resources_poll_next(al_ctx_t *ctx, uint64_t now)
{
    al_resources_t *t = ((al_ctx_host_t *)ctx->host)->resources;
    int n = al_resources_poll_collect(t, now);
    if (n < 0) {
        t->poll.error = 0;
        return n;
    }
    al_poll_entry_t *first = NULL;
    for (unsigned i = 0; i < AL_POLL_LIMIT; i++) {
        al_poll_entry_t *e = &t->poll.entries[i];
        if (e->id && e->ready && (!first || e->id < first->id)) first = e;
    }
    if (!first) return 0;
    int64_t id = (int64_t)first->id;
    first->id = 0;
    return id;
}

size_t al_resources_poll_fds(al_resources_t *t, struct pollfd *fds, uint64_t *deadline)
{
    size_t count = 0;
    *deadline = t->poll.wait_deadline_ns;
    for (unsigned i = 0; i < AL_POLL_LIMIT; i++) {
        al_poll_entry_t *e = &t->poll.entries[i];
        if (!e->id || e->ready) continue;
        if (!e->kind) {
            if (e->deadline_ns < *deadline) *deadline = e->deadline_ns;
        } else {
            al_resource_slot_t *s = lookup(t, e->kind, e->handle);
            if (s) fds[count++] = (struct pollfd){.fd = s->fd, .events = e->events};
        }
    }
    return count;
}

void al_resources_begin(al_resources_t *t)
{
    for (unsigned i = 0; i < t->high; i++)
        t->slots[i].saved_accept_error = t->slots[i].accept_error;
    t->saved_poll = t->poll;
    t->trial = true;
}

void al_resources_finish(al_resources_t *t, bool commit)
{
    for (unsigned i = 0; i < t->high; i++) {
        al_resource_slot_t *s = &t->slots[i];
        if (commit ? s->closing : s->born) release(s);
        else {
            if (commit && s->stdin_closing && s->process_fds[0] >= 0) {
                drop_fd(s->process_fds[0]);
                s->process_fds[0] = -1;
            }
            if (!commit) s->accept_error = s->saved_accept_error;
            s->closing = s->born = s->stdin_closing = false;
        }
    }
    if (!commit) t->poll = t->saved_poll;
    t->trial = false;
}

void al_resources_destroy(al_resources_t *t)
{
    for (unsigned i = 0; i < t->high; i++)
        if (t->slots[i].kind) release(&t->slots[i]);
}
