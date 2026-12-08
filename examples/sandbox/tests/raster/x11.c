#define _GNU_SOURCE
#include <X11/Xlib.h>
#include <X11/Xutil.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/socket.h>
#include <time.h>
#include "../../../../tests/e2e/linux-language/xvfb-window.h"

int main(int argc, char **argv)
{
    if (argc != 3) return 1;
    unsigned char expected[64 * 64 * 4];
    FILE *f = fopen(argv[2], "rb");
    if (!f || fread(expected, 1, sizeof expected, f) != sizeof expected || fgetc(f) != EOF) return 1;
    fclose(f);
    Display *d = XOpenDisplay(NULL);
    if (!d) return 1;
    xvfb_install_error_handler();
    struct ucred peer;
    socklen_t len = sizeof peer;
    if (getsockopt(ConnectionNumber(d), SOL_SOCKET, SO_PEERCRED, &peer, &len) ||
        peer.pid <= 0 || (unsigned long)peer.pid != strtoul(argv[1], NULL, 10)) return 1;
    int ok = 0;
    for (int attempt = 0; attempt < 100 && !ok; ++attempt) {
        Window w = find_xvfb_window(d, None, 64, 64);
        if (w != None) {
            XImage *image = XGetImage(d, w, 0, 0, 64, 64, AllPlanes, ZPixmap);
            if (image) {
                ok = !xvfb_x_error && image->red_mask == 0xff0000 && image->green_mask == 0xff00 && image->blue_mask == 0xff;
                for (int y = 0; y < 64 && ok; ++y) for (int x = 0; x < 64; ++x) {
                    size_t i = (size_t)(y * 64 + x) * 4;
                    unsigned long rgb = ((unsigned long)expected[i] << 16) | ((unsigned long)expected[i + 1] << 8) | expected[i + 2];
                    if ((XGetPixel(image, x, y) & 0xffffff) != rgb) { ok = 0; break; }
                }
                XDestroyImage(image);
            }
        }
        if (!ok) nanosleep(&(const struct timespec){.tv_nsec = 50000000}, NULL);
    }
    XCloseDisplay(d);
    if (!ok) fputs("display pixels did not match raster bytes\n", stderr);
    return ok ? 0 : 1;
}
