#define _GNU_SOURCE
#include <X11/Xlib.h>
#include <X11/Xutil.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>

#include "xvfb-window.h"

static int pixels_match(Display *display, Window window, int patched, int width, int height)
{
    xvfb_x_error = 0;
    XWindowAttributes attrs;
    if (!XGetWindowAttributes(display, window, &attrs) || xvfb_x_error ||
        attrs.map_state != IsViewable || attrs.width != width || attrs.height != height) return 0;
    XImage *image = XGetImage(display, window, 0, 0, (unsigned int)width, (unsigned int)height, AllPlanes, ZPixmap);
    if (!image || xvfb_x_error) {
        if (image) XDestroyImage(image);
        return 0;
    }
    int ok = 1;
    for (int y = 0; y < 2; ++y) {
        for (int x = 0; x < 2; ++x) {
            unsigned long pixel = XGetPixel(image, (2 * x + 1) * width / 4, (2 * y + 1) * height / 4);
            unsigned long expected = ((x == patched) ? image->red_mask : 0) |
                                     ((y == 0) ? image->green_mask : 0) |
                                     ((x == y) ? image->blue_mask : 0);
            unsigned long rgb = image->red_mask | image->green_mask | image->blue_mask;
            if ((pixel & rgb) != expected) ok = 0;
        }
    }
    XDestroyImage(image);
    return ok;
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
            Window window = find_xvfb_window(display, None, 0, 0);
            if (window != None) { printf("%lu\n", window); ok = 1; break; }
            nanosleep(&(const struct timespec){.tv_nsec = 50000000}, NULL);
        }
    } else if (!strcmp(argv[3], "resize") && argc == 5) {
        Window window = (Window)strtoul(argv[4], NULL, 10);
        if (window != None && find_xvfb_window(display, window, 0, 0) == window) {
            xvfb_x_error = 0;
            XResizeWindow(display, window, 400, 320);
            XSync(display, False);
            ok = !xvfb_x_error;
        }
    } else if (!strcmp(argv[3], "check") && argc == 8) {
        Window window = (Window)strtoul(argv[4], NULL, 10);
        int patched = atoi(argv[5]), width = atoi(argv[6]), height = atoi(argv[7]);
        for (int i = 0; i < 100; ++i) {
            if (find_xvfb_window(display, window, 0, 0) == window && pixels_match(display, window, patched, width, height)) {
                ok = 1;
                break;
            }
            nanosleep(&(const struct timespec){.tv_nsec = 50000000}, NULL);
        }
    }
    XCloseDisplay(display);
    if (!ok) fputs("window or rendered pixels did not match\n", stderr);
    return ok ? EXIT_SUCCESS : EXIT_FAILURE;
}
