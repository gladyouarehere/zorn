#define _DEFAULT_SOURCE
#define _XOPEN_SOURCE 700
#include <errno.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/resource.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

struct monitor { pid_t root; atomic_int done; long rss, pss, samples; };

/* Approximate a process tree's resident memory; tasks may exit during a scan. */
static void sample_tree(pid_t pid, long *rss, long *pss, int depth) {
    if (depth > 32) return;
    char path[128], line[256];
    snprintf(path, sizeof(path), "/proc/%ld/smaps_rollup", (long)pid);
    FILE *f = fopen(path, "r");
    if (f) {
        while (fgets(line, sizeof(line), f)) {
            long value;
            if (sscanf(line, "Rss: %ld kB", &value) == 1) *rss += value;
            if (sscanf(line, "Pss: %ld kB", &value) == 1) *pss += value;
        }
        fclose(f);
    }
    snprintf(path, sizeof(path), "/proc/%ld/task/%ld/children", (long)pid, (long)pid);
    f = fopen(path, "r");
    if (f) {
        long child;
        while (fscanf(f, "%ld", &child) == 1) sample_tree((pid_t)child, rss, pss, depth + 1);
        fclose(f);
    }
}
static void *monitor(void *opaque) {
    struct monitor *m = opaque;
    const struct timespec delay = {0, 10000000};
    while (!atomic_load(&m->done)) {
        long rss = 0, pss = 0;
        sample_tree(m->root, &rss, &pss, 0);
        if (rss > 0) {
            if (rss > m->rss) m->rss = rss;
            if (pss > m->pss) m->pss = pss;
            ++m->samples;
        }
        nanosleep(&delay, NULL);
    }
    return NULL;
}
static uint64_t ns(struct timespec t) { return (uint64_t)t.tv_sec * UINT64_C(1000000000) + (uint64_t)t.tv_nsec; }
int main(int argc, char **argv) {
    if (argc < 2) return 2;
    struct timespec start, end;
    if (clock_gettime(CLOCK_MONOTONIC, &start)) return 2;
    pid_t pid = fork();
    if (pid < 0) { perror("fork"); return 2; }
    if (!pid) { execvp(argv[1], &argv[1]); perror("execvp"); _exit(127); }
    struct monitor m = {.root = pid, .done = ATOMIC_VAR_INIT(0), .rss = 0, .pss = 0, .samples = 0};
    pthread_t thread;
    int monitored = pthread_create(&thread, NULL, monitor, &m) == 0;
    int status;
    struct rusage usage;
    pid_t waited;
    do { waited = wait4(pid, &status, 0, &usage); } while (waited < 0 && errno == EINTR);
    if (clock_gettime(CLOCK_MONOTONIC, &end)) return 2;
    atomic_store(&m.done, 1);
    if (monitored) pthread_join(thread, NULL);
    if (waited < 0) { perror("wait4"); return 2; }
    fprintf(stderr, "\n__WORD_COUNT_MEASURE__={\"wall_ns\":%llu,\"wait4_peak_rss_kib\":%ld,"
                    "\"sampled_tree_rss_kib\":%ld,\"sampled_tree_pss_kib\":%ld,\"smaps_samples\":%ld}\n",
            (unsigned long long)(ns(end) - ns(start)), usage.ru_maxrss, m.rss, m.pss, m.samples);
    if (WIFEXITED(status)) return WEXITSTATUS(status);
    return WIFSIGNALED(status) ? 128 + WTERMSIG(status) : 2;
}
