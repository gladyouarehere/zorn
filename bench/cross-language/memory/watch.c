/* Obtain the actual child's ru_maxrss, independent of the Python runner's RSS. */
#define _DEFAULT_SOURCE
#define _XOPEN_SOURCE 700
#include <errno.h>
#include <stdio.h>
#include <sys/resource.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>

int main(int argc, char **argv)
{
    int gate[2];
    if (argc < 2 || pipe(gate) != 0) return 2;
    pid_t pid = fork();
    if (pid < 0) return 2;
    if (pid == 0) {
        char c;
        close(gate[1]);
        if (read(gate[0], &c, 1) != 1) _exit(2);
        close(gate[0]);
        execvp(argv[1], &argv[1]);
        perror("execvp");
        _exit(127);
    }
    close(gate[0]);
    printf("{\"pid\":%ld}\n", (long)pid);
    fflush(stdout);
    if (write(gate[1], "x", 1) != 1) return 2;
    close(gate[1]);
    int status;
    struct rusage usage;
    pid_t waited;
    do { waited = wait4(pid, &status, 0, &usage); } while (waited < 0 && errno == EINTR);
    if (waited < 0) return 2;
    fprintf(stderr, "__ZORN_PEAK_RSS_KIB__=%ld\n", usage.ru_maxrss);
    if (WIFEXITED(status)) return WEXITSTATUS(status);
    return WIFSIGNALED(status) ? 128 + WTERMSIG(status) : 2;
}
