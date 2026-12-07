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
static int wait_tiles(Display *display, Window window, int x, int y, const unsigned long *expected, int count)
{
    unsigned long tiles[TILES_Y][TILES_X];
    for (int i = 0; i < 5000; ++i) {
        if (find_xvfb_window(display, window, 320, 240) == window && read_tiles(display, window, tiles, 0)) {
            int same = 1;
            if (count == 1) same = tiles[y][x] == expected[0];
            else for (int t = 0; t < count; ++t) same &= tiles[t / TILES_X][t % TILES_X] == expected[t];
            if (same) return 1;
        }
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
        /* pixel XID X Y COLOR: wait until tile X,Y shows COLOR (a name or #rrggbb). */
        Window window = (Window)strtoul(argv[4], NULL, 10);
        int x = atoi(argv[5]), y = atoi(argv[6]);
        unsigned long expected;
        if (window != None && x >= 0 && x < TILES_X && y >= 0 && y < TILES_Y && parse_color(argv[7], &expected))
            ok = wait_tiles(display, window, x, y, &expected, 1);
    } else if (!strcmp(argv[3], "frame") && argc == 5 + TILES_X * TILES_Y) {
        /* frame XID COLOR...: wait until every tile, row by row, shows its color. */
        Window window = (Window)strtoul(argv[4], NULL, 10);
        unsigned long expected[TILES_X * TILES_Y];
        ok = window != None;
        for (int t = 0; ok && t < TILES_X * TILES_Y; ++t) ok = parse_color(argv[5 + t], &expected[t]);
        if (ok) ok = wait_tiles(display, window, 0, 0, expected, TILES_X * TILES_Y);
    }
    XCloseDisplay(display);
    if (!ok) fputs("game window, input, or pixel did not match\n", stderr);
    return ok ? EXIT_SUCCESS : EXIT_FAILURE;
}
