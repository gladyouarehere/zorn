#define _XOPEN_SOURCE 700
/* dl_iterate_phdr and RTLD_DEFAULT have no POSIX spelling. */
#define _GNU_SOURCE
/* Admission of the linked production host (DESIGN §§6, 7.4 / A28).
 *
 * There is no compiled-in bound. check.py bounds every native service from the
 * final machine code and writes a record next to the executable
 * (<exe>.profile). The host admits itself only if that record names this
 * executable and exactly the objects loaded now (by build ID), lists every
 * service this host offers, and gives each a bound within its limit. A rebuilt
 * host, an upgraded shared object, a new service or an over-budget profile is
 * refused before any cell is loaded. */
#include "zorn_host.h"
#include "zorn_platform.h"
#include "zorn_profile.h"

#include <dlfcn.h>
#include <elf.h>
#include <link.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#define RECORD_FORMAT "zorn-host-profile 1"
#define MAX_OBJECTS 32
#define ID_CHARS 129 /* up to 64 bytes of build ID in hex */
#define NAME_CHARS 256

typedef struct {
    char name[NAME_CHARS], id[ID_CHARS];
} object_t;

typedef struct {
    object_t objects[MAX_OBJECTS];
    size_t count;
    bool overflow;
    char host[ID_CHARS];
} loaded_t;

static const char *const api_services[] = {
    "trap", "safepoint", "arena_init", "arena_destroy", "arena_alloc", "arena_free", "arena_clone_shape",
    "bytes_grow", "bytes_destroy", "bytes_clone",
    "seq_append", "seq_remove",
};
static const char *const native_services[] = {"memcpy", "memmove", "memset", "memcmp", "__stack_chk_fail"};
static const char *const dispatch_services[] = {"dispatch", "dispatch_trap"};

void __stack_chk_fail(void);

static void hex(const unsigned char *bytes, size_t n, char *out)
{
    static const char digits[] = "0123456789abcdef";
    if (n > (ID_CHARS - 1) / 2) n = (ID_CHARS - 1) / 2;
    for (size_t i = 0; i < n; i++) {
        out[2 * i] = digits[bytes[i] >> 4];
        out[2 * i + 1] = digits[bytes[i] & 15];
    }
    out[2 * n] = '\0';
}

static size_t align_up(size_t n, size_t a)
{
    return (n + a - 1) / a * a;
}

/* The build ID of the object as mapped now, not of a file on disk. */
static void build_id(const struct dl_phdr_info *info, char *out)
{
    out[0] = '\0';
    for (int i = 0; i < info->dlpi_phnum; i++) {
        const ElfW(Phdr) *ph = &info->dlpi_phdr[i];
        if (ph->p_type != PT_NOTE) continue;
        const unsigned char *p = (const unsigned char *)(info->dlpi_addr + ph->p_vaddr);
        size_t left = ph->p_memsz, a = ph->p_align >= 8 ? 8 : 4;
        const size_t head = align_up(sizeof(ElfW(Nhdr)), a);
        while (left >= head) {
            ElfW(Nhdr) n;
            memcpy(&n, p, sizeof n);
            size_t name = align_up(n.n_namesz, a), desc = align_up(n.n_descsz, a);
            if (name > left - head || desc > left - head - name) break;
            if (n.n_type == NT_GNU_BUILD_ID && n.n_namesz == 4 && memcmp(p + head, "GNU", 4) == 0) {
                hex(p + head + name, n.n_descsz, out);
                return;
            }
            p += head + name + desc;
            left -= head + name + desc;
        }
    }
}

static int collect(struct dl_phdr_info *info, size_t size, void *arg)
{
    (void)size;
    loaded_t *l = arg;
    const char *path = info->dlpi_name ? info->dlpi_name : "";
    if (!*path) {
        if (!l->host[0]) build_id(info, l->host);
        return 0;
    }
    const char *base = strrchr(path, '/');
    base = base ? base + 1 : path;
    /* The kernel's vDSO is on no service path: the cell clock is published. */
    if (strncmp(base, "linux-vdso", 10) == 0 || strncmp(base, "linux-gate", 10) == 0) return 0;
    if (l->count == MAX_OBJECTS || strlen(base) >= NAME_CHARS) {
        l->overflow = true;
        return 0;
    }
    object_t *o = &l->objects[l->count++];
    strcpy(o->name, base);
    build_id(info, o->id);
    return 0;
}

static bool refuse(zorn_host_error_t *err, const char *reason, const char *what)
{
    zorn_host_error_set(err, "E_TARGET_UNSUPPORTED", "native-service profile refused: %s", what);
    zorn_host_error_str(err, "reason", reason);
    return false;
}

static bool listed(const char *const *list, size_t n, const char *name)
{
    for (size_t i = 0; i < n; i++)
        if (strcmp(list[i], name) == 0) return true;
    return false;
}

#define LISTED(list, name) listed(list, sizeof(list) / sizeof(list[0]), name)
#define COUNT(list) (sizeof(list) / sizeof(list[0]))

static bool required(const char *name)
{
    size_t n;
    const zorn_platform_import_t *imports = zorn_platform_imports(&n);
    for (size_t i = 0; i < n; i++)
        if (strcmp(imports[i].name, name) == 0) return true;
    return LISTED(api_services, name) || LISTED(native_services, name) || LISTED(dispatch_services, name);
}

static size_t required_count(void)
{
    size_t n;
    zorn_platform_imports(&n);
    return n + COUNT(api_services) + COUNT(native_services) + COUNT(dispatch_services);
}

/* Bundles must bind the allow-listed compiler services to this executable's
 * qualified definitions, which come first in the global lookup scope. */
static bool bound_here(const char *name, zorn_fnptr_t mine)
{
    void *sym = dlsym(RTLD_DEFAULT, name);
    zorn_fnptr_t found;
    memcpy(&found, &sym, sizeof found);
    return sym && found == mine;
}

bool zorn_native_profile_admit(zorn_host_error_t *err)
{
    static char exe[4096], path[4200], detail[4400];
    ssize_t len = readlink("/proc/self/exe", exe, sizeof exe - 1);
    if (len <= 0 || (size_t)len >= sizeof exe - 1)
        return refuse(err, "native_stack_unqualified", "cannot locate the host executable");
    exe[len] = '\0';
    snprintf(path, sizeof path, "%s.profile", exe);
    FILE *f = fopen(path, "r");
    if (!f) {
        snprintf(detail, sizeof detail, "native services of this host have no qualified stack bound (no %s)", path);
        zorn_host_error_set(err, "E_TARGET_UNSUPPORTED", "%s", detail);
        zorn_host_error_str(err, "reason", "native_stack_unqualified");
        return false;
    }

    static loaded_t loaded;
    memset(&loaded, 0, sizeof loaded);
    dl_iterate_phdr(collect, &loaded);

    size_t max_services = required_count();
    char services[max_services][NAME_CHARS];
    char line[600];
    bool seen[MAX_OBJECTS] = {0}, format_ok = false, host_ok = false, limit_ok = false;
    size_t service_count = 0;
    const char *reason = NULL;
    for (unsigned n = 0; !reason && fgets(line, sizeof line, f); n++) {
        line[strcspn(line, "\n")] = '\0';
        char key[16], a[NAME_CHARS], b[NAME_CHARS], extra[2];
        int fields = sscanf(line, "%15s %255s %255s %1s", key, a, b, extra);
        if (n == 0) {
            format_ok = strcmp(line, RECORD_FORMAT) == 0;
            if (!format_ok) reason = "profile_malformed", snprintf(detail, sizeof detail, "unknown record format");
        } else if (fields == 2 && strcmp(key, "host") == 0 && !host_ok) {
            host_ok = loaded.host[0] && strcmp(a, loaded.host) == 0;
            if (!host_ok)
                reason = "profile_mismatch",
                snprintf(detail, sizeof detail, "the record qualifies host build %s, not %s", a, loaded.host);
        } else if (fields == 3 && strcmp(key, "object") == 0) {
            size_t i = 0;
            while (i < loaded.count && strcmp(loaded.objects[i].name, a) != 0) i++;
            if (i == loaded.count || strcmp(loaded.objects[i].id, b) != 0 || seen[i]) {
                reason = "profile_mismatch";
                snprintf(detail, sizeof detail, "loaded %s is not the qualified build %s", a, b);
            } else {
                seen[i] = true;
            }
        } else if (fields == 2 && strcmp(key, "limit") == 0 && !limit_ok) {
            limit_ok = strcmp(a, "262144") == 0 && ZORN_STACK_HOST_MAX == 262144u;
            if (!limit_ok)
                reason = "profile_over_budget", snprintf(detail, sizeof detail, "checked against another limit %s", a);
        } else if (fields == 3 && strcmp(key, "service") == 0) {
            char *end;
            unsigned long long bytes = strtoull(b, &end, 10);
            unsigned long long cap = strcmp(a, "dispatch") == 0 ? ZORN_STACK_FRAME_MAX : ZORN_STACK_HOST_MAX;
            bool dup = false;
            for (size_t i = 0; i < service_count; i++) dup |= strcmp(services[i], a) == 0;
            if (*end || end == b || b[0] == '-' || !required(a) || dup || service_count == max_services) {
                reason = "profile_incomplete";
                snprintf(detail, sizeof detail, "unexpected service entry %s", a);
            } else if (bytes > cap) {
                reason = "profile_over_budget";
                snprintf(detail, sizeof detail, "service %s needs %s bytes, more than its limit %llu", a, b, cap);
            } else {
                strcpy(services[service_count++], a);
            }
        } else {
            reason = "profile_malformed";
            snprintf(detail, sizeof detail, "unreadable record line %u", n + 1);
        }
    }
    bool read_error = ferror(f);
    fclose(f);
    if (reason) return refuse(err, reason, detail);
    if (read_error || !format_ok || !host_ok || !limit_ok) return refuse(err, "profile_malformed", "incomplete record");
    if (loaded.overflow) return refuse(err, "profile_mismatch", "too many loaded objects");
    for (size_t i = 0; i < loaded.count; i++) {
        if (!seen[i]) {
            snprintf(detail, sizeof detail, "loaded object %s is not qualified", loaded.objects[i].name);
            return refuse(err, "profile_mismatch", detail);
        }
    }
    if (service_count != max_services)
        return refuse(err, "profile_incomplete", "a service of this host has no bound");
    if (!bound_here("memcpy", (zorn_fnptr_t)memcpy) || !bound_here("memmove", (zorn_fnptr_t)memmove) ||
        !bound_here("memset", (zorn_fnptr_t)memset) || !bound_here("memcmp", (zorn_fnptr_t)memcmp) ||
        !bound_here("__stack_chk_fail", (zorn_fnptr_t)__stack_chk_fail))
        return refuse(err, "profile_binding", "compiler services do not bind to the qualified host code");
    return true;
}
