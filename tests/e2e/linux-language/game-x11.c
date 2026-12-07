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

/* Usage: game-x11 DISPLAY XVFB_PID find
 *        game-x11 DISPLAY XVFB_PID key WINDOW KEYSYM [--timestamps]
 *        game-x11 DISPLAY XVFB_PID pixel WINDOW X Y COLOR [--timestamps]
 * With --timestamps, a successful key or pixel command prints one JSON object of monotonic
 * nanosecond readings: key {"inject_ns", "synced_ns"} brackets the XTest press and release
 * from just before the press request until XSync returned; pixel {"first_probe_ns",
 * "last_miss_ns", "observed_ns", "probes"} gives the start of the first probe, the end of the
 * last probe that did not match (null when the first one matched) and the end of the probe that
 * read the expected pixel. */
static int timestamps_flag(int argc, char **argv, int fixed)
{
    return argc == fixed + 1 && !strcmp(argv[fixed], "--timestamps");
}

static int pixel_matches(Display *display, Window window, int x, int y, const char *color)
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
    unsigned long expected = 0;
    if (!strcmp(color, "red") || !strcmp(color, "yellow")) expected |= image->red_mask;
    if (!strcmp(color, "green") || !strcmp(color, "yellow")) expected |= image->green_mask;
    if (!strcmp(color, "blue")) expected |= image->blue_mask;
    unsigned long rgb = image->red_mask | image->green_mask | image->blue_mask;
    unsigned long pixel = XGetPixel(image, x * 20 + 10, y * 20 + 10);
    XDestroyImage(image);
    return (pixel & rgb) == expected;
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
        KeySym symbol = XStringToKeysym(argv[5]);
        KeyCode key = XKeysymToKeycode(display, symbol);
        unsigned long long inject = 0, synced = 0;
        if (window != None && find_xvfb_window(display, window, 320, 240) == window && key != 0) {
            xvfb_x_error = 0;
            XSetInputFocus(display, window, RevertToPointerRoot, CurrentTime);
            /* Xlib buffers the focus and key requests until XSync flushes them, so the press
             * reaches the server only after this reading. */
            inject = monotonic_ns();
            ok = XTestFakeKeyEvent(display, key, True, 0) && XTestFakeKeyEvent(display, key, False, 0);
            XSync(display, False);
            synced = monotonic_ns();
            if (xvfb_x_error) ok = 0;
        }
        if (ok && argc == 7) printf("{\"inject_ns\":%llu,\"synced_ns\":%llu}\n", inject, synced);
    } else if (!strcmp(argv[3], "pixel") && (argc == 8 || timestamps_flag(argc, argv, 8))) {
        Window window = (Window)strtoul(argv[4], NULL, 10);
        int x = atoi(argv[5]), y = atoi(argv[6]);
        unsigned long long first = 0, last_miss = 0, observed = 0;
        int probes = 0;
        if (window != None && x >= 0 && x < 16 && y >= 0 && y < 12) {
            for (int i = 0; i < 5000; ++i) {
                unsigned long long probe = monotonic_ns();
                if (!first) first = probe;
                ++probes;
                if (find_xvfb_window(display, window, 320, 240) == window && pixel_matches(display, window, x, y, argv[7])) {
                    observed = monotonic_ns();
                    ok = 1;
                    break;
                }
                last_miss = monotonic_ns();
                nanosleep(&(const struct timespec){.tv_nsec = 1000000}, NULL);
            }
        }
        if (ok && argc == 9) {
            char miss[24] = "null";
            if (last_miss) snprintf(miss, sizeof miss, "%llu", last_miss);
            printf("{\"first_probe_ns\":%llu,\"last_miss_ns\":%s,\"observed_ns\":%llu,\"probes\":%d}\n",
                   first, miss, observed, probes);
        }
    }
    XCloseDisplay(display);
    if (!ok) fputs("game window, input, or pixel did not match\n", stderr);
    return ok ? EXIT_SUCCESS : EXIT_FAILURE;
}
