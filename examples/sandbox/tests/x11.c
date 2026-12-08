#define _GNU_SOURCE
#include <X11/Xlib.h>
#include <X11/Xutil.h>
#include <X11/extensions/XTest.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>
#include "../../../tests/e2e/linux-language/xvfb-window.h"

static void pause_probe(void) { nanosleep(&(const struct timespec){ .tv_nsec = 20000000 }, NULL); }

int main(int argc, char **argv)
{
    if (argc < 3) return 2;
    Display *d = XOpenDisplay(NULL);
    if (!d) return 2;
    xvfb_install_error_handler();
    struct ucred peer;
    socklen_t len = sizeof peer;
    if (getsockopt(ConnectionNumber(d), SOL_SOCKET, SO_PEERCRED, &peer, &len) ||
        peer.pid <= 0 || (unsigned long)peer.pid != strtoul(argv[1], NULL, 10)) {
        fputs("display is not the private Xvfb\n", stderr);
        return 2;
    }
    const char *cmd = argv[2];
    Window w = argc > 3 ? strtoul(argv[3], NULL, 10) : None;
    int ok = 0;
    if (!strcmp(cmd, "find")) {
        for (int i = 0; i < 250 && !w; ++i) {
            w = find_xvfb_window(d, None, 0, 0);
            if (!w) pause_probe();
        }
        if (w) { printf("%lu\n", w); ok = 1; }
    } else if (!strcmp(cmd, "gone") && w) {
        for (int i = 0; i < 250; ++i) {
            if (!find_xvfb_window(d, w, 0, 0)) { ok = 1; break; }
            pause_probe();
        }
    } else if (!strcmp(cmd, "key") && w && argc == 6) {
        KeySym sym = XStringToKeysym(argv[4]);
        KeyCode code = XKeysymToKeycode(d, sym);
        XSetInputFocus(d, w, RevertToPointerRoot, CurrentTime);
        ok = code && XTestFakeKeyEvent(d, code, !strcmp(argv[5], "down"), 0);
        XSync(d, False);
        ok = ok && !xvfb_x_error;
    } else if (!strcmp(cmd, "resize") && w && argc == 6) {
        /* Keep the enlarged window wholly visible to XGetImage on the private screen. */
        XMoveResizeWindow(d, w, 0, 0, (unsigned int)strtoul(argv[4], NULL, 10),
                          (unsigned int)strtoul(argv[5], NULL, 10));
        XSync(d, False);
        ok = !xvfb_x_error;
    } else if (!strcmp(cmd, "close") && w) {
        XEvent event = { .xclient = { .type = ClientMessage, .display = d, .window = w,
            .message_type = XInternAtom(d, "WM_PROTOCOLS", False), .format = 32,
            .data.l = { (long)XInternAtom(d, "WM_DELETE_WINDOW", False), CurrentTime } } };
        ok = XSendEvent(d, w, False, NoEventMask, &event);
        XSync(d, False);
        ok = ok && !xvfb_x_error;
    } else if (!strcmp(cmd, "capture") && w && argc == 5) {
        XWindowAttributes attrs;
        xvfb_x_error = 0;
        if (XGetWindowAttributes(d, w, &attrs) && attrs.width == 320 && attrs.height == 180) {
            XImage *image = XGetImage(d, w, 0, 0, 320, 180, AllPlanes, ZPixmap);
            struct timespec captured;
            if (image && !xvfb_x_error && image->red_mask == 0xff0000 &&
                image->green_mask == 0xff00 && image->blue_mask == 0xff &&
                clock_gettime(CLOCK_MONOTONIC, &captured) == 0) {
                FILE *f = fopen(argv[4], "wb");
                if (f) {
                    unsigned char row[320 * 3];
                    ok = 1;
                    for (int y = 0; y < 180 && ok; ++y) {
                        for (int x = 0; x < 320; ++x) {
                            unsigned long rgb = XGetPixel(image, x, y);
                            row[x * 3] = (unsigned char)(rgb >> 16);
                            row[x * 3 + 1] = (unsigned char)(rgb >> 8);
                            row[x * 3 + 2] = (unsigned char)rgb;
                        }
                        ok = fwrite(row, 1, sizeof row, f) == sizeof row;
                    }
                    if (fclose(f) != 0) ok = 0;
                    if (ok) printf("%lld\n", (long long)captured.tv_sec * 1000000000LL + captured.tv_nsec);
                }
            }
            if (image) XDestroyImage(image);
        }
    } else if (!strcmp(cmd, "match") && w && argc == 6) {
        int scale = atoi(argv[5]);
        unsigned char expected[320 * 180 * 4];
        FILE *f = fopen(argv[4], "rb");
        if (!f || fread(expected, 1, sizeof expected, f) != sizeof expected || fgetc(f) != EOF || scale < 1) return 2;
        fclose(f);
        for (int attempt = 0; attempt < 250 && !ok; ++attempt) {
            XWindowAttributes attrs;
            xvfb_x_error = 0;
            if (XGetWindowAttributes(d, w, &attrs) && attrs.width == 320 * scale && attrs.height == 180 * scale) {
                XImage *image = XGetImage(d, w, 0, 0, (unsigned int)attrs.width, (unsigned int)attrs.height, AllPlanes, ZPixmap);
                if (image) {
                    ok = !xvfb_x_error && image->red_mask == 0xff0000 && image->green_mask == 0xff00 && image->blue_mask == 0xff;
                    for (int y = 0; y < attrs.height && ok; ++y) for (int x = 0; x < attrs.width; ++x) {
                        size_t i = (size_t)((y / scale) * 320 + x / scale) * 4;
                        unsigned long rgb = ((unsigned long)expected[i] << 16) | ((unsigned long)expected[i + 1] << 8) | expected[i + 2];
                        if ((XGetPixel(image, x, y) & 0xffffff) != rgb) { ok = 0; break; }
                    }
                    XDestroyImage(image);
                }
            }
            if (!ok) pause_probe();
        }
    }
    XCloseDisplay(d);
    if (!ok) fprintf(stderr, "X11 %s failed\n", cmd);
    return ok ? 0 : 1;
}
