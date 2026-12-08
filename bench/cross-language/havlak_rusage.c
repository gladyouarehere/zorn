/* Run one benchmark process and report its resource usage after it exits.
 *
 *   havlak_rusage COMMAND [ARG...]
 *
 * The child is forked by this small launcher, so its peak RSS does not inherit
 * the Python coordinator's high-water mark. After wait4, the last stderr line
 * is __ZORN_PEAK_RSS_KIB__=<kib>, preceded by __HAVLAK_RUSAGE__=<json> with the
 * child's user and system CPU time, page faults and context switches. The
 * values cover the whole process: startup, warmup, timed work and exit. */
#define _DEFAULT_SOURCE
#define _XOPEN_SOURCE 700
#include <errno.h>
#include <stdio.h>
#include <sys/resource.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>

static long long nanoseconds(struct timeval tv)
{
    return (long long)tv.tv_sec * 1000000000LL + (long long)tv.tv_usec * 1000LL;
}

int main(int argc, char **argv)
{
    if (argc < 2) {
        fputs("usage: havlak_rusage COMMAND [ARG...]\n", stderr);
        return 2;
    }
    pid_t pid = fork();
    if (pid < 0) {
        perror("fork");
        return 2;
    }
    if (pid == 0) {
        execvp(argv[1], &argv[1]);
        perror("execvp");
        _exit(127);
    }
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
    fprintf(stderr,
            "\n__HAVLAK_RUSAGE__={\"user_ns\":%lld,\"system_ns\":%lld,\"minor_faults\":%ld,"
            "\"major_faults\":%ld,\"voluntary_switches\":%ld,\"involuntary_switches\":%ld}\n",
            nanoseconds(usage.ru_utime), nanoseconds(usage.ru_stime), usage.ru_minflt, usage.ru_majflt,
            usage.ru_nvcsw, usage.ru_nivcsw);
    fprintf(stderr, "__ZORN_PEAK_RSS_KIB__=%ld\n", usage.ru_maxrss);
    if (WIFEXITED(status)) return WEXITSTATUS(status);
    return WIFSIGNALED(status) ? 128 + WTERMSIG(status) : 2;
}
