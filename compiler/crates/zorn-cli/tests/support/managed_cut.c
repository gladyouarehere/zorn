/* Linux process-test fixture: consume one private marker at the selected journal row. */
#define _GNU_SOURCE
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <unistd.h>

#ifdef TEST_HOST_MARKER
int __wrap_fsync(int fd) {
    const char *marker = TEST_HOST_MARKER;
#else
int fsync(int fd) {
    const char *marker = getenv("ZORN_TEST_SYNC_MARKER");
#endif
    FILE *arm = marker ? fopen(marker, "r") : NULL;
    if (arm) {
        char journal[4096], tag[128], action[32];
        int ok = fgets(journal, sizeof journal, arm) && fgets(tag, sizeof tag, arm) && fgets(action, sizeof action, arm);
        fclose(arm);
        if (ok) {
            journal[strcspn(journal, "\n")] = tag[strcspn(tag, "\n")] = '\0';
            struct stat actual, target;
            if (!fstat(fd, &actual) && !stat(journal, &target) && actual.st_dev == target.st_dev && actual.st_ino == target.st_ino) {
                FILE *file = fopen(journal, "r");
                char tail[4096];
                if (!file || fseeko(file, actual.st_size > 4095 ? actual.st_size - 4095 : 0, SEEK_SET)) _exit(90);
                size_t n = fread(tail, 1, sizeof tail - 1, file);
                fclose(file);
                if (n && tail[n - 1] == '\n') {
                    tail[n - 1] = '\0';
                    const char *row = strrchr(tail, '\n');
                    if (strstr(row ? row + 1 : tail, tag) && !unlink(marker)) {
                        if (!strcmp(action, "fail")) { errno = EIO; return -1; }
                        if (!strcmp(action, "after") && syscall(SYS_fsync, fd)) _exit(91);
                        _exit(86);
                    }
                }
            }
        }
    }
    return (int)syscall(SYS_fsync, fd);
}
