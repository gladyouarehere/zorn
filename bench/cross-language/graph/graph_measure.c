/* Child peak RSS plus optional process-wide user-mode perf counters.
 * Counters include startup, graph construction, output and descendant threads. */
#define _DEFAULT_SOURCE
#define _GNU_SOURCE
#define _XOPEN_SOURCE 700
#include <errno.h>
#include <inttypes.h>
#include <linux/perf_event.h>
#include <stdio.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/resource.h>
#include <sys/syscall.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>
struct count {
    uint64_t value, enabled, running;
};
static int counter(pid_t child, uint64_t config) {
    struct perf_event_attr attr = {0};
    attr.type = PERF_TYPE_HARDWARE;
    attr.size = sizeof attr;
    attr.config = config;
    attr.disabled = 1;
    attr.inherit = 1;
    attr.exclude_kernel = 1;
    attr.exclude_hv = 1;
    attr.read_format = PERF_FORMAT_TOTAL_TIME_ENABLED | PERF_FORMAT_TOTAL_TIME_RUNNING;
    return (int)syscall(SYS_perf_event_open, &attr, child, -1, -1, 0);
}
int main(int argc, char **argv) {
    if (argc < 3 || (strcmp(argv[1], "0") && strcmp(argv[1], "1")))
        return 2;
    int measure = !strcmp(argv[1], "1"), gate[2];
    if (pipe(gate) < 0) {
        perror("pipe");
        return 2;
    }
    pid_t pid = fork();
    if (pid < 0) {
        perror("fork");
        return 2;
    }
    if (pid == 0) {
        char c;
        close(gate[1]);
        if (read(gate[0], &c, 1) != 1)
            _exit(125);
        close(gate[0]);
        execvp(argv[2], &argv[2]);
        perror("execvp");
        _exit(127);
    }
    close(gate[0]);
    const uint64_t configs[4] = {PERF_COUNT_HW_BRANCH_INSTRUCTIONS, PERF_COUNT_HW_BRANCH_MISSES,
                                 PERF_COUNT_HW_CACHE_REFERENCES, PERF_COUNT_HW_CACHE_MISSES};
    int fds[4] = {-1, -1, -1, -1};
    if (measure)
        for (int i = 0; i < 4; i++) {
            fds[i] = counter(pid, configs[i]);
            if (fds[i] < 0 || ioctl(fds[i], PERF_EVENT_IOC_ENABLE, 0) < 0) {
                perror("perf_event_open/enable (use --pmu and an accessible PMU)");
                close(gate[1]);
                (void)waitpid(pid, NULL, 0);
                return 2;
            }
        }
    if (write(gate[1], "x", 1) != 1) {
        perror("gate");
        return 2;
    }
    close(gate[1]);
    int status;
    struct rusage usage;
    pid_t waited;
    do {
        waited = wait4(pid, &status, 0, &usage);
    } while (waited < 0 && errno == EINTR);
    if (waited < 0) {
        perror("wait4");
        return 2;
    }
    if (measure) {
        struct count counts[4];
        for (int i = 0; i < 4; i++) {
            ssize_t got = read(fds[i], &counts[i], sizeof counts[i]);
            if (got != (ssize_t)sizeof counts[i] || !counts[i].running) {
                fprintf(stderr,
                        "hardware counter %d did not produce data (bytes=%zd, enabled=%" PRIu64
                        ", running=%" PRIu64 ")\n",
                        i, got, got == (ssize_t)sizeof counts[i] ? counts[i].enabled : 0,
                        got == (ssize_t)sizeof counts[i] ? counts[i].running : 0);
                return 2;
            }
        }
        fprintf(stderr, "\n__GRAPH_PERF__={");
        const char *names[4] = {"branches", "branch_misses", "cache_references", "cache_misses"};
        for (int i = 0; i < 4; i++) {
            fprintf(stderr,
                    "%s\"%s\":{\"value\":%" PRIu64 ",\"enabled_ns\":%" PRIu64 ",\"running_ns\":%" PRIu64 "}",
                    i ? "," : "", names[i], counts[i].value, counts[i].enabled, counts[i].running);
            close(fds[i]);
        }
        fprintf(stderr, "}\n");
    }
    fprintf(stderr, "\n__ZORN_PEAK_RSS_KIB__=%ld\n", usage.ru_maxrss);
    if (WIFEXITED(status))
        return WEXITSTATUS(status);
    return WIFSIGNALED(status) ? 128 + WTERMSIG(status) : 2;
}
