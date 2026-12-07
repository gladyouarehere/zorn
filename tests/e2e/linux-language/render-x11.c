#define _GNU_SOURCE
#include <X11/Xlib.h>
#include <X11/Xutil.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>

#include "xvfb-window.h"

static int window_matches(Display *display, Window window, int width, int height)
{
    XWindowAttributes attrs;
    xvfb_x_error = 0;
    return XGetWindowAttributes(display, window, &attrs) && !xvfb_x_error &&
           attrs.map_state == IsViewable && attrs.width == width && attrs.height == height;
}

static int rgb_matches(Display *display, Window window, int x, int y, int r, int g, int b)
{
    XImage *image = XGetImage(display, window, x, y, 1, 1, AllPlanes, ZPixmap);
    int ok = 0;
    if (image && !xvfb_x_error) {
        unsigned long rgb = image->red_mask | image->green_mask | image->blue_mask;
        unsigned long expected = (r ? image->red_mask : 0) | (g ? image->green_mask : 0) |
                                 (b ? image->blue_mask : 0);
        ok = (XGetPixel(image, 0, 0) & rgb) == expected;
    }
    if (image) XDestroyImage(image);
    return ok;
}

static int pixels_match(Display *display, Window window, int patched, int width, int height)
{
    if (!window_matches(display, window, width, height)) return 0;
    for (int y = 0; y < 2; ++y)
        for (int x = 0; x < 2; ++x)
            if (!rgb_matches(display, window, (2 * x + 1) * width / 4, (2 * y + 1) * height / 4,
                             x == patched, y == 0, x == y)) return 0;
    return 1;
}

static int pattern_matches(Display *display, Window window, int width, int height,
                           int source_w, int source_h, int phase)
{
    if (!window_matches(display, window, width, height)) return 0;
    /* Check adjacent pixels at all four corners, the center and tile edges.
     * Each coordinate participates in the pattern, even on a wide window. */
    const int xs[] = {0, 255, width / 2, 4095, 8191, width - 2};
    const int ys[] = {0, 255, height / 2, 4095, height - 2};
    for (size_t j = 0; j < sizeof ys / sizeof ys[0]; ++j) {
        if (ys[j] < 0 || ys[j] >= height - 1) continue;
        for (size_t i = 0; i < sizeof xs / sizeof xs[0]; ++i) {
            if (xs[i] < 0 || xs[i] >= width - 1) continue;
            for (int y = ys[j]; y <= ys[j] + 1; ++y) {
                for (int x = xs[i]; x <= xs[i] + 1; ++x) {
                    int sx = (int)((long long)x * source_w / width);
                    int sy = (int)((long long)y * source_h / height);
                    if (!rgb_matches(display, window, x, y, (sx + phase) % 2, sy % 2,
                                     (sx + sy) % 3 == 0)) return 0;
                }
            }
        }
    }
    return 1;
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
    if (!strcmp(argv[3], "find") && (argc == 4 || argc == 6)) {
        int width = argc == 6 ? atoi(argv[4]) : 0;
        int height = argc == 6 ? atoi(argv[5]) : 0;
        for (int i = 0; i < 100; ++i) {
            Window window = find_xvfb_window(display, None, width, height);
            if (window != None) { printf("%lu\n", window); ok = 1; break; }
            nanosleep(&(const struct timespec){.tv_nsec = 50000000}, NULL);
        }
    } else if (!strcmp(argv[3], "resize") && argc == 7) {
        Window window = (Window)strtoul(argv[4], NULL, 10);
        if (window != None && find_xvfb_window(display, window, 0, 0) == window) {
            xvfb_x_error = 0;
            XResizeWindow(display, window, (unsigned)atoi(argv[5]), (unsigned)atoi(argv[6]));
            XSync(display, False);
            ok = !xvfb_x_error;
        }
    } else if ((!strcmp(argv[3], "check") && argc == 8) ||
               (!strcmp(argv[3], "pattern") && argc == 10)) {
        Window window = (Window)strtoul(argv[4], NULL, 10);
        int phase = atoi(argv[5]), width = atoi(argv[6]), height = atoi(argv[7]);
        for (int i = 0; i < 100; ++i) {
            if (find_xvfb_window(display, window, 0, 0) == window) {
                ok = argc == 8 ? pixels_match(display, window, phase, width, height) :
                     pattern_matches(display, window, width, height, atoi(argv[8]), atoi(argv[9]), phase);
                if (ok) break;
            }
            nanosleep(&(const struct timespec){.tv_nsec = 50000000}, NULL);
        }
    }
    XCloseDisplay(display);
    if (!ok) fputs("window or rendered pixels did not match\n", stderr);
    return ok ? EXIT_SUCCESS : EXIT_FAILURE;
}
