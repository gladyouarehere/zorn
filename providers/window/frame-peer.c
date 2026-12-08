/* Transport test peer: the provider's receiving side of frame.h without SDL.
 *
 * frame-peer SOCKET serves one window connection at a time on SOCKET with the
 * same open and frame checks as the display process. It checks every byte of
 * every frame against the test pattern, then returns the ring space. Each
 * line on stdout is one observation:
 *
 *   open WIDTH HEIGHT CAPACITY
 *   frame SEQ WIDTH HEIGHT STAMP FNV1A64 ok|bad@INDEX
 *   refused ERRNO            (open or frame refused; the connection ends)
 *   closed                   (the host ended the connection)
 *
 * SEQ is the transport sequence number. The pattern of a frame of N bytes:
 * bytes 0..3 and N-4..N-1 both hold STAMP, a 32-bit little-endian number the
 * sender chooses (a cell's own frame counter, which a rollback can rewind
 * although the frame stays queued); every other byte i is i % 251. Stopping the
 * process (SIGSTOP) pauses the consumer. ZORN_WINDOW_PROVIDER_BUDGET
 * bounds the accepted arena as in the display process. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>

#define ZORN_WINDOW_RECEIVER
#include "frame.h"

static uint64_t check_pattern(const unsigned char *p, uint64_t n, uint32_t *stamp, uint64_t *bad)
{
    uint64_t hash = UINT64_C(14695981039346656037);
    *stamp = (uint32_t)p[0] | (uint32_t)p[1] << 8 | (uint32_t)p[2] << 16 | (uint32_t)p[3] << 24;
    *bad = UINT64_MAX;
    for (uint64_t i = 0; i < n; i++) {
        uint8_t expect;
        if (i < 4) expect = p[i];
        else if (i >= n - 4) expect = (uint8_t)(*stamp >> (8 * (i - (n - 4))));
        else expect = (uint8_t)(i % 251);
        if (p[i] != expect && *bad == UINT64_MAX) *bad = i;
        hash = (hash ^ p[i]) * UINT64_C(1099511628211);
    }
    return hash;
}

static void serve(int fd, uint64_t limit)
{
    struct pollfd ready = {fd, POLLIN, 0};
    if (poll(&ready, 1, -1) <= 0) return;
    zorn_window_rx_t rx = {0};
    int refused = zorn_window_rx_open(fd, limit, &rx);
    if (refused) {
        const uint32_t event[3] = {ZORN_WINDOW_ERROR, (uint32_t)refused, 0};
        (void)send(fd, event, sizeof event, MSG_NOSIGNAL | MSG_DONTWAIT);
        printf("refused %d\n", refused);
        return;
    }
    printf("open %" PRIu32 " %" PRIu32 " %" PRIu64 "\n", rx.width, rx.height, rx.capacity);
    for (;;) {
        if (poll(&ready, 1, -1) < 0) {
            if (errno == EINTR) continue;
            break;
        }
        zorn_window_frame_msg_t frame;
        const unsigned char *pixels;
        int got = zorn_window_rx_frame(fd, &rx, &frame, &pixels);
        if (got == 0) continue;
        if (got < 0) {
            if (got == -EPROTO) {
                const uint32_t event[3] = {ZORN_WINDOW_ERROR, EPROTO, 0};
                (void)send(fd, event, sizeof event, MSG_NOSIGNAL | MSG_DONTWAIT);
                printf("refused %d\n", EPROTO);
            } else {
                printf("closed\n");
            }
            break;
        }
        uint64_t bad;
        uint32_t stamp;
        uint64_t hash = check_pattern(pixels, frame.length, &stamp, &bad);
        zorn_window_rx_release(&rx, frame.seq);
        printf("frame %" PRIu64 " %" PRIu32 " %" PRIu32 " %" PRIu32 " %016" PRIx64, frame.seq, frame.width,
               frame.height, stamp, hash);
        if (bad == UINT64_MAX) printf(" ok\n");
        else printf(" bad@%" PRIu64 "\n", bad);
    }
    zorn_window_rx_close(&rx);
}

int main(int argc, char **argv)
{
    if (argc != 2 || argv[1][0] != '/' || strlen(argv[1]) >= sizeof ((struct sockaddr_un *)0)->sun_path) {
        fprintf(stderr, "usage: frame-peer /absolute/socket\n");
        return 2;
    }
    setvbuf(stdout, NULL, _IOLBF, 0);
    const uint64_t limit = zorn_window_parse_budget(getenv("ZORN_WINDOW_PROVIDER_BUDGET"),
                                                  ZORN_WINDOW_PROVIDER_BUDGET_DEFAULT);
    struct sockaddr_un address = {.sun_family = AF_UNIX};
    memcpy(address.sun_path, argv[1], strlen(argv[1]) + 1);
    int server = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0);
    mode_t old = umask(0077);
    if (server < 0 || bind(server, (struct sockaddr *)&address, sizeof address) < 0 || listen(server, 4) < 0) {
        perror("frame-peer socket");
        return 1;
    }
    umask(old);
    for (;;) {
        int client = accept4(server, NULL, NULL, SOCK_NONBLOCK | SOCK_CLOEXEC);
        if (client < 0) {
            if (errno == EINTR) continue;
            perror("frame-peer accept");
            return 1;
        }
        struct ucred peer;
        socklen_t length = sizeof peer;
        if (getsockopt(client, SOL_SOCKET, SO_PEERCRED, &peer, &length) == 0 && length == sizeof peer &&
            peer.uid == geteuid())
            serve(client, limit);
        close(client);
    }
}
