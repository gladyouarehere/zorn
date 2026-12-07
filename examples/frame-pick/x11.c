#define _GNU_SOURCE
#include <X11/Xlib.h>
#include <X11/Xutil.h>
#include <errno.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>

#include "../../tests/e2e/linux-language/xvfb-window.h"

static int check_pixel(Display *display, Window window, int x, int y, unsigned long rgb)
{
    XWindowAttributes attr;
    xvfb_x_error = 0;
    if (!XGetWindowAttributes(display, window, &attr) || xvfb_x_error ||
        attr.map_state != IsViewable || x >= attr.width || y >= attr.height) return 0;
    XImage *image = XGetImage(display, window, x, y, 1, 1, AllPlanes, ZPixmap);
    if (!image) return 0;
    unsigned long pixel = XGetPixel(image, 0, 0);
    int match = !xvfb_x_error && image->red_mask == 0xff0000u && image->green_mask == 0xff00u &&
                image->blue_mask == 0xffu && (pixel & 0xffffffu) == rgb;
    XDestroyImage(image);
    return match;
}

int main(int argc, char **argv)
{
    if (argc < 2) return EXIT_FAILURE;
    Display *display = XOpenDisplay(NULL);
    if (!display) return EXIT_FAILURE;
    xvfb_install_error_handler();
    struct ucred peer;
    socklen_t len = sizeof peer;
    const char *xvfb = getenv("FRAME_PICK_XVFB");
    if (!xvfb || getsockopt(ConnectionNumber(display), SOL_SOCKET, SO_PEERCRED, &peer, &len) != 0 ||
        peer.pid <= 0 || (unsigned long)peer.pid != strtoul(xvfb, NULL, 10)) {
        XCloseDisplay(display);
        return EXIT_FAILURE;
    }
    int matched = 0;
    if (!strcmp(argv[1], "resize") && argc == 4) {
        Window window = find_xvfb_window(display, None, 0, 0);
        if (window != None) {
            XResizeWindow(display, window, (unsigned int)atoi(argv[2]), (unsigned int)atoi(argv[3]));
            XSync(display, False);
            matched = !xvfb_x_error;
        }
    } else if (!strcmp(argv[1], "pixel") && argc == 5) {
        for (int i = 0; i < 100; ++i) {
            Window window = find_xvfb_window(display, None, 0, 0);
            if (window != None && check_pixel(display, window, atoi(argv[2]), atoi(argv[3]),
                                             strtoul(argv[4], NULL, 16))) {
                matched = 1;
                break;
            }
            nanosleep(&(const struct timespec){.tv_nsec = 50000000}, NULL);
        }
    }
    XCloseDisplay(display);
    return matched ? EXIT_SUCCESS : EXIT_FAILURE;
}
