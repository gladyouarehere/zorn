#include "zorn_host_base.h"

#ifdef __linux__
#include <fcntl.h>
#include <sys/stat.h>

/* Pin the operator-selected directory before any cell or worker starts. */
static int files_root_fd = -1;

__attribute__((constructor)) static void files_init_root(void)
{
    const char *path = getenv("ZORN_FILES_ROOT");
    if (path && path[0] == '/')
        files_root_fd = open(path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
}

ZORN_SERVICE static zorn_resource_slot_t *files_dir(zorn_ctx_t *ctx, zorn_handle_t h)
{
    if (zorn_resource_fd(ctx, ZORN_RESOURCE_FILE_DIR, h) < 0) return NULL;
    return &((zorn_ctx_host_t *)ctx->host)->resources->slots[h.index - ZORN_RESOURCE_INDEX_BASE];
}

/* Only a single component is accepted; directory handles provide traversal. */
ZORN_SERVICE static int files_name(const zorn_bytes_t *name, char out[256])
{
    if (!name->len || name->len > 255) return -EINVAL;
    if (name->data[0] == '.' && (name->len == 1 ||
        (name->len == 2 && name->data[1] == '.'))) return -EINVAL;
    for (uint32_t i = 0; i < name->len; i++) {
        if (!name->data[i] || name->data[i] == '/') return -EINVAL;
        out[i] = (char)name->data[i];
    }
    out[name->len] = '\0';
    return 0;
}

ZORN_SERVICE static zorn_handle_t zorn_files_root(zorn_ctx_t *ctx)
{
    if (files_root_fd < 0) return (zorn_handle_t){0};
    long fd = syscall(SYS_openat, files_root_fd, ".", O_RDONLY | O_DIRECTORY | O_CLOEXEC, 0);
    return zorn_resource_adopt(ctx, ZORN_RESOURCE_FILE_DIR, (int)fd);
}

ZORN_SERVICE static zorn_handle_t zorn_files_dir_open(zorn_ctx_t *ctx, zorn_handle_t h, const zorn_bytes_t *name)
{
    zorn_resource_slot_t *dir = files_dir(ctx, h);
    if (!dir) return (zorn_handle_t){0};
    char *component = ((zorn_ctx_host_t *)ctx->host)->resources->file_names[0];
    int error = files_name(name, component);
    if (error) {
        dir->accept_error = error;
        return (zorn_handle_t){0};
    }
    long fd = syscall(SYS_openat, dir->fd, component,
                      O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC, 0);
    if (fd < 0) {
        dir->accept_error = -errno;
        return (zorn_handle_t){0};
    }
    zorn_handle_t result = zorn_resource_adopt(ctx, ZORN_RESOURCE_FILE_DIR, (int)fd);
    dir->accept_error = result.gen ? 0 : -EMFILE;
    return result;
}

ZORN_SERVICE static zorn_handle_t zorn_files_open(zorn_ctx_t *ctx, zorn_handle_t h,
                                             const zorn_bytes_t *name, uint32_t mode)
{
    zorn_resource_slot_t *dir = files_dir(ctx, h);
    if (!dir) return (zorn_handle_t){0};
    char *component = ((zorn_ctx_host_t *)ctx->host)->resources->file_names[0];
    int error = files_name(name, component);
    if (!error && (!(mode & 3u) || (mode & ~31u) || ((mode & 4u) && !(mode & 2u)) ||
                   ((mode & 8u) && !(mode & 4u)) || ((mode & 16u) && !(mode & 2u))))
        error = -EINVAL;
    if (error) {
        dir->accept_error = error;
        return (zorn_handle_t){0};
    }
    int flags = (mode & 3u) == 3u ? O_RDWR : (mode & 2u) ? O_WRONLY : O_RDONLY;
    flags |= O_NOFOLLOW | O_NONBLOCK | O_NOCTTY | O_CLOEXEC;
    if (mode & 4u) flags |= O_CREAT;
    if (mode & 8u) flags |= O_EXCL;
    long fd = syscall(SYS_openat, dir->fd, component, flags, 0600);
    if (fd < 0) {
        dir->accept_error = -errno;
        return (zorn_handle_t){0};
    }
    struct stat *st = &((zorn_ctx_host_t *)ctx->host)->resources->file_stat;
    if (syscall(SYS_fstat, fd, st) < 0) error = -errno;
    else if (!S_ISREG(st->st_mode)) error = -EINVAL;
    else if ((mode & 16u) && syscall(SYS_ftruncate, fd, 0) < 0) error = -errno;
    if (error) {
        (void)syscall(SYS_close, fd);
        dir->accept_error = error;
        return (zorn_handle_t){0};
    }
    zorn_handle_t result = zorn_resource_adopt(ctx, ZORN_RESOURCE_FILE, (int)fd);
    dir->accept_error = result.gen ? 0 : -EMFILE;
    return result;
}

ZORN_SERVICE static int64_t zorn_files_open_error(zorn_ctx_t *ctx, zorn_handle_t h)
{
    zorn_resource_slot_t *dir = files_dir(ctx, h);
    return dir ? dir->accept_error : -EBADF;
}

ZORN_SERVICE static int64_t zorn_files_next(zorn_ctx_t *ctx, zorn_handle_t h,
                                        zorn_bytes_t *buf, uint64_t start)
{
    int fd = zorn_resource_fd(ctx, ZORN_RESOURCE_FILE_DIR, h);
    if (fd < 0) return -EBADF;
    if (!stream_range(buf, start, 255)) return -EINVAL;
    unsigned char *entry = ((zorn_ctx_host_t *)ctx->host)->resources->file_entry;
    long n = syscall(SYS_getdents64, fd, entry, 280);
    if (n < 0) return -(int64_t)errno;
    if (!n) return 0;
    uint16_t reclen;
    int64_t next;
    if (n < 20) return -EIO;
    memcpy(&next, entry + 8, sizeof next);
    memcpy(&reclen, entry + 16, sizeof reclen);
    if (reclen < 20 || reclen > (unsigned long)n) return -EIO;
    size_t len = 0;
    while (19 + len < reclen && entry[19 + len]) len++;
    if (!len || len > 255 || 19 + len == reclen) return -EIO;
    if (syscall(SYS_lseek, fd, next, SEEK_SET) < 0) return -(int64_t)errno;
    memcpy(buf->data + start, entry + 19, len);
    return (int64_t)len;
}

ZORN_SERVICE static int64_t zorn_files_read(zorn_ctx_t *ctx, zorn_handle_t h, zorn_bytes_t *buf,
                                        uint64_t start, uint64_t count)
{
    int fd = zorn_resource_fd(ctx, ZORN_RESOURCE_FILE, h);
    if (fd < 0) return -EBADF;
    if (!stream_range(buf, start, count)) return -EINVAL;
    if (!count) return 0;
    if (count > 4096) count = 4096;
    long n = ZORN_SYS_READ(fd, buf->data + start, (size_t)count);
    return n < 0 ? -(int64_t)errno : (int64_t)n;
}

ZORN_SERVICE static int64_t zorn_files_write(zorn_ctx_t *ctx, zorn_handle_t h, const zorn_bytes_t *buf,
                                         uint64_t start, uint64_t count)
{
    int fd = zorn_resource_fd(ctx, ZORN_RESOURCE_FILE, h);
    if (fd < 0) return -EBADF;
    if (!stream_range(buf, start, count)) return -EINVAL;
    if (!count) return 0;
    if (count > 4096) count = 4096;
    long n = ZORN_SYS_WRITE(fd, buf->data + start, (size_t)count);
    return n < 0 ? -(int64_t)errno : (int64_t)n;
}

ZORN_SERVICE static int64_t zorn_files_sync(zorn_ctx_t *ctx, zorn_handle_t h, bool data_only)
{
    int fd = zorn_resource_fd(ctx, ZORN_RESOURCE_FILE, h);
    if (fd < 0) return -EBADF;
    long result = syscall(data_only ? SYS_fdatasync : SYS_fsync, fd);
    return result < 0 ? -(int64_t)errno : 0;
}

ZORN_SERVICE static int64_t zorn_files_rename(zorn_ctx_t *ctx, zorn_handle_t from, const zorn_bytes_t *old_name,
                                          zorn_handle_t to, const zorn_bytes_t *new_name)
{
    int old_fd = zorn_resource_fd(ctx, ZORN_RESOURCE_FILE_DIR, from);
    int new_fd = zorn_resource_fd(ctx, ZORN_RESOURCE_FILE_DIR, to);
    if (old_fd < 0 || new_fd < 0) return -EBADF;
    zorn_resources_t *resources = ((zorn_ctx_host_t *)ctx->host)->resources;
    char *old_component = resources->file_names[0], *new_component = resources->file_names[1];
    if (files_name(old_name, old_component) || files_name(new_name, new_component)) return -EINVAL;
    /* RENAME_NOREPLACE is required: silently replacing a file loses data. */
    long result = syscall(SYS_renameat2, old_fd, old_component, new_fd, new_component, 1u);
    return result < 0 ? -(int64_t)errno : 0;
}

ZORN_SERVICE static int64_t zorn_files_unlink(zorn_ctx_t *ctx, zorn_handle_t h, const zorn_bytes_t *name)
{
    int fd = zorn_resource_fd(ctx, ZORN_RESOURCE_FILE_DIR, h);
    if (fd < 0) return -EBADF;
    char *component = ((zorn_ctx_host_t *)ctx->host)->resources->file_names[0];
    if (files_name(name, component)) return -EINVAL;
    long result = syscall(SYS_unlinkat, fd, component, 0);
    return result < 0 ? -(int64_t)errno : 0;
}
#else
ZORN_SERVICE static zorn_handle_t zorn_files_root(zorn_ctx_t *ctx)
{ (void)ctx; return (zorn_handle_t){0}; }
ZORN_SERVICE static zorn_handle_t zorn_files_dir_open(zorn_ctx_t *ctx, zorn_handle_t h, const zorn_bytes_t *name)
{ (void)ctx; (void)h; (void)name; return (zorn_handle_t){0}; }
ZORN_SERVICE static zorn_handle_t zorn_files_open(zorn_ctx_t *ctx, zorn_handle_t h, const zorn_bytes_t *name, uint32_t mode)
{ (void)ctx; (void)h; (void)name; (void)mode; return (zorn_handle_t){0}; }
ZORN_SERVICE static int64_t zorn_files_open_error(zorn_ctx_t *ctx, zorn_handle_t h)
{ (void)ctx; (void)h; return -EBADF; }
ZORN_SERVICE static int64_t zorn_files_next(zorn_ctx_t *ctx, zorn_handle_t h, zorn_bytes_t *buf, uint64_t start)
{ (void)ctx; (void)h; (void)buf; (void)start; return -EBADF; }
ZORN_SERVICE static int64_t zorn_files_read(zorn_ctx_t *ctx, zorn_handle_t h, zorn_bytes_t *buf, uint64_t start, uint64_t count)
{ (void)ctx; (void)h; (void)buf; (void)start; (void)count; return -EBADF; }
ZORN_SERVICE static int64_t zorn_files_write(zorn_ctx_t *ctx, zorn_handle_t h, const zorn_bytes_t *buf, uint64_t start, uint64_t count)
{ (void)ctx; (void)h; (void)buf; (void)start; (void)count; return -EBADF; }
ZORN_SERVICE static int64_t zorn_files_sync(zorn_ctx_t *ctx, zorn_handle_t h, bool data_only)
{ (void)ctx; (void)h; (void)data_only; return -EBADF; }
ZORN_SERVICE static int64_t zorn_files_rename(zorn_ctx_t *ctx, zorn_handle_t from, const zorn_bytes_t *old_name,
                                          zorn_handle_t to, const zorn_bytes_t *new_name)
{ (void)ctx; (void)from; (void)old_name; (void)to; (void)new_name; return -EBADF; }
ZORN_SERVICE static int64_t zorn_files_unlink(zorn_ctx_t *ctx, zorn_handle_t h, const zorn_bytes_t *name)
{ (void)ctx; (void)h; (void)name; return -EBADF; }
#endif

ZORN_SERVICE static bool zorn_files_close(zorn_ctx_t *ctx, zorn_handle_t h)
{
    return zorn_resource_close(ctx, ZORN_RESOURCE_FILE, h);
}

ZORN_SERVICE static bool zorn_files_dir_close(zorn_ctx_t *ctx, zorn_handle_t h)
{
    return zorn_resource_close(ctx, ZORN_RESOURCE_FILE_DIR, h);
}
