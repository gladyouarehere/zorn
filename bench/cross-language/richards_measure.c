/* Process peak RSS and optional Linux user-mode hardware branch counters.
 * Counters include startup, warmup, timers and all descendant threads. */
#define _DEFAULT_SOURCE
#define _GNU_SOURCE
#define _XOPEN_SOURCE 700
#include <errno.h>
#include <inttypes.h>
#include <linux/perf_event.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/resource.h>
#include <sys/syscall.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>

struct count { uint64_t value, enabled, running; };
static int counter(pid_t child, uint64_t config)
{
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
int main(int argc, char **argv)
{
    if (argc < 3 || (strcmp(argv[1], "0") && strcmp(argv[1], "1"))) return 2;
    int measure = !strcmp(argv[1], "1");
    int gate[2];
    if (pipe(gate) < 0) { perror("pipe"); return 2; }
    pid_t pid = fork();
    if (pid < 0) { perror("fork"); return 2; }
    if (pid == 0) {
        char byte;
        close(gate[1]);
        if (read(gate[0], &byte, 1) != 1) _exit(125);
        close(gate[0]);
        execvp(argv[2], &argv[2]);
        perror("execvp");
        _exit(127);
    }
    close(gate[0]);
    int branches = -1, misses = -1;
    if (measure) {
        branches = counter(pid, PERF_COUNT_HW_BRANCH_INSTRUCTIONS);
        misses = counter(pid, PERF_COUNT_HW_BRANCH_MISSES);
        if (branches < 0 || misses < 0 || ioctl(branches, PERF_EVENT_IOC_ENABLE, 0) < 0 ||
            ioctl(misses, PERF_EVENT_IOC_ENABLE, 0) < 0) {
            perror("perf_event_open/enable (use --pmu and an accessible PMU)");
            close(gate[1]);
            (void)waitpid(pid, NULL, 0);
            return 2;
        }
    }
    if (write(gate[1], "x", 1) != 1) { perror("gate"); return 2; }
    close(gate[1]);
    int status;
    struct rusage usage;
    pid_t waited;
    do { waited = wait4(pid, &status, 0, &usage); } while (waited < 0 && errno == EINTR);
    if (waited < 0) { perror("wait4"); return 2; }
    if (measure) {
        struct count b, m;
        if (read(branches, &b, sizeof b) != (ssize_t)sizeof b ||
            read(misses, &m, sizeof m) != (ssize_t)sizeof m || !b.running || !m.running) {
            fprintf(stderr, "hardware branch counters did not produce data\n");
            return 2;
        }
        fprintf(stderr, "\n__RICHARDS_PERF__={\"branches\":%" PRIu64 ",\"branch_misses\":%" PRIu64
                ",\"branches_enabled_ns\":%" PRIu64 ",\"branches_running_ns\":%" PRIu64
                ",\"misses_enabled_ns\":%" PRIu64 ",\"misses_running_ns\":%" PRIu64 "}\n",
                b.value, m.value, b.enabled, b.running, m.enabled, m.running);
        close(branches);
        close(misses);
    }
    fprintf(stderr, "\n__ZORN_PEAK_RSS_KIB__=%ld\n", usage.ru_maxrss);
    if (WIFEXITED(status)) return WEXITSTATUS(status);
    return WIFSIGNALED(status) ? 128 + WTERMSIG(status) : 2;
}
