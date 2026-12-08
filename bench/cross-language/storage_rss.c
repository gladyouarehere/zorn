/* Measure the child's peak RSS without inheriting the Python runner's high-water mark. */
#define _DEFAULT_SOURCE
#define _XOPEN_SOURCE 700
#include <errno.h>
#include <stdio.h>
#include <string.h>
#include <sys/resource.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>

int main(int argc, char **argv)
{
    int report_signal = argc > 1 && strcmp(argv[1], "--report-child-signal") == 0;
    if (report_signal) { --argc; ++argv; }
    if (argc < 2) return 2;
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
    if (report_signal && WIFSIGNALED(status)) fprintf(stderr, "\n__ZORN_CHILD_SIGNAL__=%d", WTERMSIG(status));
    fprintf(stderr, "\n__ZORN_PEAK_RSS_KIB__=%ld\n", usage.ru_maxrss);
    if (WIFEXITED(status)) return WEXITSTATUS(status);
    return WIFSIGNALED(status) ? 128 + WTERMSIG(status) : 2;
}
