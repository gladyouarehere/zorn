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

static XImage *game_image(Display *display, Window window)
{
    xvfb_x_error = 0;
    XWindowAttributes attrs;
    if (!XGetWindowAttributes(display, window, &attrs) || xvfb_x_error ||
        attrs.map_state != IsViewable || attrs.width != 320 || attrs.height != 240)
        return NULL;
    XImage *image = XGetImage(display, window, 0, 0, 320, 240, AllPlanes, ZPixmap);
    if (image && xvfb_x_error) {
        XDestroyImage(image);
        return NULL;
    }
    return image;
}

static int pixel_matches(Display *display, Window window, int x, int y, const char *color)
{
    XImage *image = game_image(display, window);
    if (!image) return 0;
    unsigned long expected = 0;
    if (!strcmp(color, "red") || !strcmp(color, "yellow")) expected |= image->red_mask;
    if (!strcmp(color, "green") || !strcmp(color, "yellow")) expected |= image->green_mask;
    if (!strcmp(color, "blue")) expected |= image->blue_mask;
    unsigned long rgb = image->red_mask | image->green_mask | image->blue_mask;
    unsigned long pixel = XGetPixel(image, x * 20 + 10, y * 20 + 10);
    XDestroyImage(image);
    return (pixel & rgb) == expected;
}

/* One server-side snapshot, in tile order. Reject a partial draw or overlay even
 * if the centre of every tile still has the expected colour. */
static int sample(Display *display, Window window)
{
    XImage *image = game_image(display, window);
    if (!image) return 0;
    const unsigned long rgb = image->red_mask | image->green_mask | image->blue_mask;
    unsigned long tiles[12][16];
    int ok = image->red_mask == 0xff0000 && image->green_mask == 0xff00 && image->blue_mask == 0xff;
    for (int y = 0; ok && y < 240; ++y) {
        for (int x = 0; x < 320; ++x) {
            unsigned long pixel = XGetPixel(image, x, y) & rgb;
            if (x % 20 == 0 && y % 20 == 0) tiles[y / 20][x / 20] = pixel;
            else if (tiles[y / 20][x / 20] != pixel) { ok = 0; break; }
        }
    }
    XDestroyImage(image);
    if (ok) {
        for (int y = 0; y < 12; ++y)
            for (int x = 0; x < 16; ++x)
                printf("%06lx", tiles[y][x]);
        putchar('\n');
    }
    return ok;
}

static int send_key(Display *display, Window window, const char *name)
{
    KeyCode key = XKeysymToKeycode(display, XStringToKeysym(name));
    if (window == None || find_xvfb_window(display, window, 320, 240) != window || key == 0) return 0;
    xvfb_x_error = 0;
    XSetInputFocus(display, window, RevertToPointerRoot, CurrentTime);
    int ok = XTestFakeKeyEvent(display, key, True, 0) && XTestFakeKeyEvent(display, key, False, 0);
    XSync(display, False);
    return ok && !xvfb_x_error;
}

static int watch(Display *display, Window window)
{
    char line[64], key[32], extra;
    while (fgets(line, sizeof line, stdin)) {
        if (strcmp(line, "sample\n") == 0) {
            if (!sample(display, window)) puts("error");
        } else if (sscanf(line, "key %31s %c", key, &extra) == 1) {
            puts(send_key(display, window, key) ? "ok" : "error");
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
    } else if (!strcmp(argv[3], "key") && argc == 6) {
        Window window = (Window)strtoul(argv[4], NULL, 10);
        ok = send_key(display, window, argv[5]);
    } else if (!strcmp(argv[3], "watch") && argc == 5) {
        Window window = (Window)strtoul(argv[4], NULL, 10);
        if (window != None) ok = watch(display, window);
    } else if (!strcmp(argv[3], "sample") && argc == 5) {
        Window window = (Window)strtoul(argv[4], NULL, 10);
        if (window != None) ok = sample(display, window);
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
