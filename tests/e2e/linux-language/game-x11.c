#define _GNU_SOURCE
#include <X11/Xlib.h>
#include <X11/Xutil.h>
#include <X11/extensions/XTest.h>
#include <X11/keysym.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>

#include "xvfb-window.h"

/* CLOCK_MONOTONIC is system-wide, so these readings compare directly with the benchmark's
 * time.monotonic_ns(), the window and sound provider traces and the host's step timing. */
static unsigned long long monotonic_ns(void)
{
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (unsigned long long)t.tv_sec * 1000000000ull + (unsigned long long)t.tv_nsec;
}

/* With --timestamps as the last argument, a successful key or pixel command prints one JSON
 * object of monotonic nanosecond readings: key {"inject_ns", "synced_ns"} brackets the XTest
 * press and release from just before the press request until XSync returned; pixel
 * {"first_probe_ns", "last_miss_ns", "observed_ns", "probes"} gives the start of the first
 * probe, the end of the last probe that did not match (null when the first one matched) and
 * the end of the probe that read the expected pixel. */
static int timestamps_flag(int argc, char **argv, int fixed)
{
    return argc == fixed + 1 && !strcmp(argv[fixed], "--timestamps");
}

/* The probe readings of one wait for --timestamps; last_miss stays 0 when the first probe matched. */
typedef struct { unsigned long long first, last_miss, observed; int probes; } probe_times_t;

#define TILES_X 16
#define TILES_Y 12

/* Parse a color name or #rrggbb into 0xRRGGBB. */
static int parse_color(const char *text, unsigned long *rgb)
{
    static const struct { const char *name; unsigned long rgb; } names[] = {
        {"black", 0x000000}, {"red", 0xff0000}, {"green", 0x00ff00},
        {"blue", 0x0000ff}, {"yellow", 0xffff00},
    };
    for (size_t i = 0; i < sizeof names / sizeof names[0]; ++i) {
        if (!strcmp(text, names[i].name)) { *rgb = names[i].rgb; return 1; }
    }
    if (text[0] != '#' || strlen(text) != 7 || strspn(text + 1, "0123456789abcdefABCDEF") != 6) return 0;
    *rgb = strtoul(text + 1, NULL, 16);
    return 1;
}

/* Scale one masked channel of a visual's pixel to eight bits. */
static unsigned long channel(unsigned long pixel, unsigned long mask)
{
    if (!mask) return 0;
    int shift = 0;
    while (!((mask >> shift) & 1)) ++shift;
    unsigned long max = mask >> shift;
    return (((pixel & mask) >> shift) * 255 + max / 2) / max;
}

/* Read the center of every tile of the 320x240 window as 0xRRGGBB. */
static int read_tiles(Display *display, Window window, unsigned long tiles[TILES_Y][TILES_X],
                      int uniform)
{
    xvfb_x_error = 0;
    XWindowAttributes attrs;
    if (!XGetWindowAttributes(display, window, &attrs) || xvfb_x_error ||
        attrs.map_state != IsViewable || attrs.width != 320 || attrs.height != 240)
        return 0;
    XImage *image = XGetImage(display, window, 0, 0, 320, 240, AllPlanes, ZPixmap);
    if (!image || xvfb_x_error) {
        if (image) XDestroyImage(image);
        return 0;
    }
    for (int y = 0; y < TILES_Y; ++y) {
        for (int x = 0; x < TILES_X; ++x) {
            unsigned long pixel = XGetPixel(image, x * 20 + 10, y * 20 + 10);
            if (uniform) {
                unsigned long mask = image->red_mask | image->green_mask | image->blue_mask;
                for (int dy = 0; dy < 20; ++dy) {
                    for (int dx = 0; dx < 20; ++dx) {
                        if ((XGetPixel(image, x * 20 + dx, y * 20 + dy) & mask) != (pixel & mask)) {
                            XDestroyImage(image);
                            return 0;
                        }
                    }
                }
            }
            tiles[y][x] = channel(pixel, image->red_mask) << 16 |
                          channel(pixel, image->green_mask) << 8 | channel(pixel, image->blue_mask);
        }
    }
    XDestroyImage(image);
    return 1;
}

/* Wait until the shown tiles match: one tile (count 1) or the whole frame. */
static int wait_tiles(Display *display, Window window, int x, int y, const unsigned long *expected, int count,
                      probe_times_t *times)
{
    unsigned long tiles[TILES_Y][TILES_X];
    for (int i = 0; i < 5000; ++i) {
        if (times) {
            unsigned long long probe = monotonic_ns();
            if (!times->first) times->first = probe;
            ++times->probes;
        }
        if (find_xvfb_window(display, window, 320, 240) == window && read_tiles(display, window, tiles, 0)) {
            int same = 1;
            if (count == 1) same = tiles[y][x] == expected[0];
            else for (int t = 0; t < count; ++t) same &= tiles[t / TILES_X][t % TILES_X] == expected[t];
            if (same) {
                if (times) times->observed = monotonic_ns();
                return 1;
            }
        }
        if (times) times->last_miss = monotonic_ns();
        nanosleep(&(const struct timespec){.tv_nsec = 1000000}, NULL);
    }
    if (find_xvfb_window(display, window, 320, 240) == window && read_tiles(display, window, tiles, 0)) {
        if (count == 1) {
            fprintf(stderr, "tile %d,%d shows #%06lx\n", x, y, tiles[y][x]);
        } else {
            for (int t = 0; t < count; ++t)
                fprintf(stderr, "%s#%06lx%s", tiles[t / TILES_X][t % TILES_X] == expected[t] ? " " : "*",
                        tiles[t / TILES_X][t % TILES_X], t % TILES_X == TILES_X - 1 ? "\n" : "");
        }
    }
    return 0;
}

/* A pinned-window snapshot for the benchmark, including every pixel of each tile. */
static int sample(Display *display, Window window)
{
    unsigned long tiles[TILES_Y][TILES_X];
    if (!read_tiles(display, window, tiles, 1)) return 0;
    for (int y = 0; y < TILES_Y; ++y)
        for (int x = 0; x < TILES_X; ++x)
            printf("%06lx", tiles[y][x]);
    putchar('\n');
    return 1;
}

/* STAMPS, if given, receives the monotonic times just before the press and after XSync returned. */
static int send_key(Display *display, Window window, const char *name, unsigned long long stamps[2])
{
    KeyCode key = XKeysymToKeycode(display, XStringToKeysym(name));
    if (window == None || find_xvfb_window(display, window, 320, 240) != window || key == 0) return 0;
    xvfb_x_error = 0;
    XSetInputFocus(display, window, RevertToPointerRoot, CurrentTime);
    /* Xlib buffers the focus and key requests until XSync flushes them, so the press
     * reaches the server only after this reading. */
    if (stamps) stamps[0] = monotonic_ns();
    int ok = XTestFakeKeyEvent(display, key, True, 0) && XTestFakeKeyEvent(display, key, False, 0);
    XSync(display, False);
    if (stamps) stamps[1] = monotonic_ns();
    return ok && !xvfb_x_error;
}

static int watch(Display *display, Window window)
{
    char line[64], key[32], extra;
    while (fgets(line, sizeof line, stdin)) {
        if (strcmp(line, "sample\n") == 0) {
            if (!sample(display, window)) puts("error");
        } else if (sscanf(line, "key %31s %c", key, &extra) == 1) {
            puts(send_key(display, window, key, NULL) ? "ok" : "error");
        } else {
            puts("error");
        }
        if (fflush(stdout) != 0) return 0;
    }
    return !ferror(stdin);
}

int main(int argc, char **argv)
{
    if (argc < 4) return EXIT_FAILURE;
    Display *display = XOpenDisplay(argv[1]);
    if (!display) return EXIT_FAILURE;
    xvfb_install_error_handler();
    struct ucred peer;
    socklen_t len = sizeof peer;
    if (getsockopt(ConnectionNumber(display), SOL_SOCKET, SO_PEERCRED, &peer, &len) != 0 ||
        peer.pid <= 0 || (unsigned long)peer.pid != strtoul(argv[2], NULL, 10)) {
        fputs("X11 server is not the test Xvfb process\n", stderr);
        XCloseDisplay(display);
        return EXIT_FAILURE;
    }

    int ok = 0;
    if (!strcmp(argv[3], "find") && argc == 4) {
        for (int i = 0; i < 100; ++i) {
            Window window = find_xvfb_window(display, None, 320, 240);
            if (window != None) { printf("%lu\n", window); ok = 1; break; }
            nanosleep(&(const struct timespec){.tv_nsec = 50000000}, NULL);
        }
    } else if (!strcmp(argv[3], "key") && (argc == 6 || timestamps_flag(argc, argv, 6))) {
        Window window = (Window)strtoul(argv[4], NULL, 10);
        unsigned long long stamps[2] = {0, 0};
        ok = send_key(display, window, argv[5], stamps);
        if (ok && argc == 7) printf("{\"inject_ns\":%llu,\"synced_ns\":%llu}\n", stamps[0], stamps[1]);
    } else if (!strcmp(argv[3], "watch") && argc == 5) {
        Window window = (Window)strtoul(argv[4], NULL, 10);
        if (window != None) ok = watch(display, window);
    } else if (!strcmp(argv[3], "sample") && argc == 5) {
        Window window = (Window)strtoul(argv[4], NULL, 10);
        if (window != None) ok = sample(display, window);
    } else if (!strcmp(argv[3], "pixel") && (argc == 8 || timestamps_flag(argc, argv, 8))) {
        /* pixel XID X Y COLOR: wait until tile X,Y shows COLOR (a name or #rrggbb). */
        Window window = (Window)strtoul(argv[4], NULL, 10);
        int x = atoi(argv[5]), y = atoi(argv[6]);
        unsigned long expected;
        probe_times_t times = {0, 0, 0, 0};
        if (window != None && x >= 0 && x < TILES_X && y >= 0 && y < TILES_Y && parse_color(argv[7], &expected))
            ok = wait_tiles(display, window, x, y, &expected, 1, &times);
        if (ok && argc == 9) {
            char miss[24] = "null";
            if (times.last_miss) snprintf(miss, sizeof miss, "%llu", times.last_miss);
            printf("{\"first_probe_ns\":%llu,\"last_miss_ns\":%s,\"observed_ns\":%llu,\"probes\":%d}\n",
                   times.first, miss, times.observed, times.probes);
        }
    } else if (!strcmp(argv[3], "frame") && argc == 5 + TILES_X * TILES_Y) {
        /* frame XID COLOR...: wait until every tile, row by row, shows its color. */
        Window window = (Window)strtoul(argv[4], NULL, 10);
        unsigned long expected[TILES_X * TILES_Y];
        ok = window != None;
        for (int t = 0; ok && t < TILES_X * TILES_Y; ++t) ok = parse_color(argv[5 + t], &expected[t]);
        if (ok) ok = wait_tiles(display, window, 0, 0, expected, TILES_X * TILES_Y, NULL);
    }
    XCloseDisplay(display);
    if (!ok) fputs("game window, input, or pixel did not match\n", stderr);
    return ok ? EXIT_SUCCESS : EXIT_FAILURE;
}
