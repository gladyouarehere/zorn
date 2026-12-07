#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <poll.h>
#include <signal.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#include <pulse/simple.h>

#define PACKET_MAX 4096
#define CLIENTS_MAX 16
#define FRAME_BYTES 4u
#define SAMPLE_RATE 48000u
#define NS_PER_SEC UINT64_C(1000000000)
#define TRACE_LINE_MAX 384

static volatile sig_atomic_t stopping;
static void stop(int sig) { (void)sig; stopping = 1; }

/* --trace FILE (benchmark instrumentation; nothing reaches the client): one JSON object per
 * underrun and one per finished stream, with CLOCK_MONOTONIC nanoseconds. Each line is one write
 * to an O_APPEND descriptor, so the lines of concurrent streams stay whole. */
static int trace_fd = -1;

/* The trace's model of an ideal 48 kHz sink that starts playing with a stream's first packet. A
 * packet that arrives after every earlier frame would have been played is an underrun; the sink
 * then restarts from that packet. The end of a stream is not an underrun. The model measures the
 * producer's delivery against real time in both modes; it is not the audio server's own count. */
typedef struct {
    uint64_t start_ns; /* when the modeled sink last started from an empty buffer */
    uint64_t frames;   /* frames accepted since start_ns */
    uint64_t packets, bytes, underruns, gap_ns, max_gap_ns, first_ns, last_ns;
} stream_clock_t;

static uint64_t monotonic_ns(void)
{
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint64_t)t.tv_sec * NS_PER_SEC + (uint64_t)t.tv_nsec;
}

/* A failed trace write loses the line but never the stream. */
static void trace_write(const char *line, int length)
{
    if (length <= 0 || length >= TRACE_LINE_MAX) return;
    size_t left = (size_t)length;
    while (left) {
        ssize_t written = write(trace_fd, line, left);
        if (written < 0 && errno == EINTR) continue;
        if (written <= 0) return;
        line += written;
        left -= (size_t)written;
    }
}

/* Playing time of FRAMES at 48 kHz, without overflow for any realistic stream. */
static uint64_t frames_ns(uint64_t frames)
{
    return frames / SAMPLE_RATE * NS_PER_SEC + frames % SAMPLE_RATE * NS_PER_SEC / SAMPLE_RATE;
}

static void account_packet(stream_clock_t *s, uint64_t now, size_t n)
{
    if (!s->packets) {
        s->first_ns = s->start_ns = now;
    } else {
        uint64_t due = s->start_ns + frames_ns(s->frames);
        if (now > due) {
            uint64_t gap = now - due;
            char line[TRACE_LINE_MAX];
            s->underruns++;
            s->gap_ns += gap;
            if (gap > s->max_gap_ns) s->max_gap_ns = gap;
            trace_write(line, snprintf(line, sizeof line,
                "{\"stage\":\"sound_underrun\",\"pid\":%ld,\"packet\":%" PRIu64 ",\"due_ns\":%" PRIu64
                ",\"arrival_ns\":%" PRIu64 ",\"gap_ns\":%" PRIu64 "}\n",
                (long)getpid(), s->packets + 1, due, now, gap));
            s->start_ns = now;
            s->frames = 0;
        }
    }
    s->frames += n / FRAME_BYTES;
    s->packets++;
    s->bytes += n;
    s->last_ns = now;
}

static void trace_stream(const stream_clock_t *s, const char *sink, int result)
{
    char line[TRACE_LINE_MAX], first[24] = "null", last[24] = "null";
    if (s->packets) {
        snprintf(first, sizeof first, "%" PRIu64, s->first_ns);
        snprintf(last, sizeof last, "%" PRIu64, s->last_ns);
    }
    trace_write(line, snprintf(line, sizeof line,
        "{\"stage\":\"sound_stream\",\"pid\":%ld,\"sink\":\"%s\",\"packets\":%" PRIu64
        ",\"bytes\":%" PRIu64 ",\"underruns\":%" PRIu64 ",\"underrun_ns\":%" PRIu64
        ",\"max_gap_ns\":%" PRIu64 ",\"first_ns\":%s,\"last_ns\":%s,\"end_ns\":%" PRIu64 ",\"ok\":%s}\n",
        (long)getpid(), sink, s->packets, s->bytes, s->underruns, s->gap_ns, s->max_gap_ns, first, last,
        monotonic_ns(), result ? "false" : "true"));
}

static bool write_all(int fd, const unsigned char *p, size_t n)
{
    while (n) {
        ssize_t written = write(fd, p, n);
        if (written < 0 && errno == EINTR) continue;
        if (written <= 0) return false;
        p += written;
        n -= (size_t)written;
    }
    return true;
}

static int serve_stream(int fd, const char *capture, stream_clock_t *timing)
{
    int file = -1, error = 0;
    pa_simple *audio = NULL;
    if (capture) {
        file = open(capture, O_WRONLY | O_APPEND | O_CREAT | O_CLOEXEC, 0600);
        if (file < 0) return 1;
    } else {
        const pa_sample_spec spec = { PA_SAMPLE_S16LE, 48000, 2 };
        const pa_buffer_attr attr = { 16384, 8192, (uint32_t)-1, (uint32_t)-1, (uint32_t)-1 };
        audio = pa_simple_new(NULL, "agentlang", PA_STREAM_PLAYBACK, NULL, "effects", &spec,
                              NULL, &attr, &error);
        if (!audio) return 1;
    }
    unsigned char data[PACKET_MAX];
    int result = 0;
    for (;;) {
        ssize_t n = recv(fd, data, sizeof data, MSG_TRUNC);
        if (n < 0 && errno == EINTR) continue;
        if (n == 0) break;
        if (n < 0 || n > PACKET_MAX || n % 4) {
            result = 1;
            break;
        }
        if (trace_fd >= 0) account_packet(timing, monotonic_ns(), (size_t)n);
        if (capture ? !write_all(file, data, (size_t)n)
                    : pa_simple_write(audio, data, (size_t)n, &error) < 0) {
            result = 1;
            break;
        }
    }
    if (audio) {
        if (pa_simple_drain(audio, &error) < 0) result = 1;
        pa_simple_free(audio);
    }
    if (file >= 0 && close(file) < 0) result = 1;
    return result;
}

static int serve(int fd, const char *capture)
{
    stream_clock_t timing = {0};
    int result = serve_stream(fd, capture, &timing);
    if (trace_fd >= 0) trace_stream(&timing, capture ? "capture" : "playback", result);
    return result;
}

static bool socket_address(struct sockaddr_un *addr, socklen_t *len)
{
    const char *path = getenv("AGENTLANG_SOUND_SOCKET");
    const char *dir = getenv("XDG_RUNTIME_DIR");
    int n;
    if (path && *path) n = snprintf(addr->sun_path, sizeof addr->sun_path, "%s", path);
    else if (dir && *dir) n = snprintf(addr->sun_path, sizeof addr->sun_path, "%s/agentlang-sound.sock", dir);
    else return false;
    if (n <= 0 || (size_t)n >= sizeof addr->sun_path || addr->sun_path[0] != '/') return false;
    char parent[sizeof addr->sun_path];
    memcpy(parent, addr->sun_path, (size_t)n + 1);
    char *slash = strrchr(parent, '/');
    if (slash == parent) slash[1] = '\0';
    else *slash = '\0';
    struct stat st;
    if (lstat(parent, &st) < 0 || !S_ISDIR(st.st_mode) || st.st_uid != geteuid() || (st.st_mode & 077))
        return false;
    addr->sun_family = AF_UNIX;
    *len = (socklen_t)(offsetof(struct sockaddr_un, sun_path) + (size_t)n + 1);
    return true;
}

static void reap(pid_t *children)
{
    for (size_t i = 0; i < CLIENTS_MAX; ++i) {
        if (children[i]) {
            pid_t done = waitpid(children[i], NULL, WNOHANG);
            if (done == children[i] || (done < 0 && errno == ECHILD)) children[i] = 0;
        }
    }
}

int main(int argc, char **argv)
{
    const char *capture = NULL, *trace = NULL;
    for (int i = 1; i < argc; i += 2) {
        const char **option = strcmp(argv[i], "--capture") == 0 ? &capture
                            : strcmp(argv[i], "--trace") == 0 ? &trace : NULL;
        if (!option || *option || i + 1 >= argc) {
            fprintf(stderr, "usage: agentlang-sound [--capture PCM_FILE] [--trace TRACE_FILE]\n");
            return 2;
        }
        *option = argv[i + 1];
    }
    if (trace) {
        trace_fd = open(trace, O_WRONLY | O_APPEND | O_CREAT | O_CLOEXEC, 0600);
        if (trace_fd < 0) { perror("open sound trace"); return 1; }
    }
    struct sockaddr_un address = {0};
    socklen_t length;
    if (!socket_address(&address, &length)) {
        fprintf(stderr, "sound socket needs an absolute path in a private, owned directory\n");
        return 1;
    }
    int server = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC | SOCK_NONBLOCK, 0);
    if (server < 0) { perror("socket"); return 1; }
    mode_t old_mask = umask(0077);
    int bound = bind(server, (struct sockaddr *)&address, length);
    umask(old_mask);
    if (bound < 0) { perror("bind sound socket"); close(server); return 1; }
    struct stat original;
    if (lstat(address.sun_path, &original) < 0) {
        perror("stat sound socket"); close(server); return 1;
    }
    if (listen(server, CLIENTS_MAX) < 0) {
        perror("listen sound socket");
        struct stat current;
        if (lstat(address.sun_path, &current) == 0 && current.st_dev == original.st_dev &&
            current.st_ino == original.st_ino) (void)unlink(address.sun_path);
        close(server);
        return 1;
    }
    struct sigaction action = {0};
    action.sa_handler = stop;
    sigemptyset(&action.sa_mask);
    sigaction(SIGTERM, &action, NULL);
    sigaction(SIGINT, &action, NULL);
    pid_t children[CLIENTS_MAX] = {0};
    while (!stopping) {
        struct pollfd pfd = {server, POLLIN, 0};
        int ready = poll(&pfd, 1, 200);
        if (ready < 0) { if (errno == EINTR) continue; break; }
        reap(children);
        if (!ready || !(pfd.revents & POLLIN)) continue;
        int client = accept4(server, NULL, NULL, SOCK_CLOEXEC);
        if (client < 0) {
            if (errno == EINTR || errno == EAGAIN || errno == EWOULDBLOCK || errno == ECONNABORTED) continue;
            break;
        }
        struct ucred peer;
        socklen_t peer_len = sizeof peer;
        if (getsockopt(client, SOL_SOCKET, SO_PEERCRED, &peer, &peer_len) < 0 ||
            peer_len != sizeof peer || peer.uid != geteuid()) { close(client); continue; }
        size_t slot = 0;
        while (slot < CLIENTS_MAX && children[slot]) ++slot;
        if (slot == CLIENTS_MAX) { close(client); continue; }
        pid_t child = fork();
        if (child == 0) {
            signal(SIGTERM, SIG_DFL);
            signal(SIGINT, SIG_DFL);
            if (stopping) _exit(1);
            close(server);
            int result = serve(client, capture);
            close(client);
            _exit(result);
        }
        close(client);
        if (child > 0) children[slot] = child;
    }
    close(server);
    for (size_t i = 0; i < CLIENTS_MAX; ++i) if (children[i]) kill(children[i], SIGTERM);
    for (size_t i = 0; i < CLIENTS_MAX; ++i) if (children[i]) (void)waitpid(children[i], NULL, 0);
    struct stat current;
    if (lstat(address.sun_path, &current) == 0 && current.st_dev == original.st_dev &&
        current.st_ino == original.st_ino) (void)unlink(address.sun_path);
    return 0;
}
