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
    } else if (!strcmp(argv[3], "key") && argc == 6) {
        Window window = (Window)strtoul(argv[4], NULL, 10);
        KeySym symbol = XStringToKeysym(argv[5]);
        KeyCode key = XKeysymToKeycode(display, symbol);
        if (window != None && find_xvfb_window(display, window, 320, 240) == window && key != 0) {
            xvfb_x_error = 0;
            XSetInputFocus(display, window, RevertToPointerRoot, CurrentTime);
            ok = XTestFakeKeyEvent(display, key, True, 0) && XTestFakeKeyEvent(display, key, False, 0);
            XSync(display, False);
            if (xvfb_x_error) ok = 0;
        }
    } else if (!strcmp(argv[3], "pixel") && argc == 8) {
        Window window = (Window)strtoul(argv[4], NULL, 10);
        int x = atoi(argv[5]), y = atoi(argv[6]);
        if (window != None && x >= 0 && x < 16 && y >= 0 && y < 12) {
            for (int i = 0; i < 5000; ++i) {
                if (find_xvfb_window(display, window, 320, 240) == window && pixel_matches(display, window, x, y, argv[7])) {
                    ok = 1;
                    break;
                }
                nanosleep(&(const struct timespec){.tv_nsec = 1000000}, NULL);
            }
        }
    }
    XCloseDisplay(display);
    if (!ok) fputs("game window, input, or pixel did not match\n", stderr);
    return ok ? EXIT_SUCCESS : EXIT_FAILURE;
}
