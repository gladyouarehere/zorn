#define _GNU_SOURCE
#include <X11/Xlib.h>
#include <X11/extensions/XTest.h>
#include <X11/keysym.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>

#include "xvfb-window.h"

static int inject(Display *display, Window window)
{
    KeyCode key = XKeysymToKeycode(display, XK_a);
    if (!key) return 0;
    xvfb_x_error = 0;
    XSetInputFocus(display, window, RevertToPointerRoot, CurrentTime);
    if (!XTestFakeKeyEvent(display, key, True, 0) || !XTestFakeKeyEvent(display, key, False, 0)) return 0;
    XResizeWindow(display, window, 420, 300);
    XEvent event = { .xclient = {
        .type = ClientMessage,
        .display = display,
        .window = window,
        .message_type = XInternAtom(display, "WM_PROTOCOLS", False),
        .format = 32,
        .data.l = { (long)XInternAtom(display, "WM_DELETE_WINDOW", False), CurrentTime },
    }};
    int sent = XSendEvent(display, window, False, NoEventMask, &event);
    XSync(display, False);
    return sent && !xvfb_x_error;
}

int main(int argc, char **argv)
{
    if (argc != 3 && argc != 4) return EXIT_FAILURE;
    unsigned long server = strtoul(argv[2], NULL, 10);
    int observe = argc == 4 && strcmp(argv[3], "find") == 0;
    Window target = argc == 4 && !observe ? strtoul(argv[3], NULL, 10) : None;
    if (!server || (argc == 4 && !observe && target == None)) return EXIT_FAILURE;
    Display *display = XOpenDisplay(argv[1]);
    if (display == NULL) {
        fputs("cannot open Xvfb display\n", stderr);
        return EXIT_FAILURE;
    }
    xvfb_install_error_handler();
    struct ucred peer;
    socklen_t len = sizeof(peer);
    if (getsockopt(ConnectionNumber(display), SOL_SOCKET, SO_PEERCRED, &peer, &len) != 0 ||
        peer.pid <= 0 || (unsigned long)peer.pid != server) {
        fputs("X11 server is not the test Xvfb process\n", stderr);
        XCloseDisplay(display);
        return EXIT_FAILURE;
    }
    int ok = 0;
    for (unsigned int i = 0; i < 100; ++i) {
        Window window = find_xvfb_window(display, target, 320, 240);
        if (target != None && window == None) {
            ok = 1;
            break;
        }
        if (target == None && window != None) {
            ok = observe || inject(display, window);
            if (ok) printf("%lu\n", window);
            else fputs("cannot inject XTest key or WM_DELETE_WINDOW event\n", stderr);
            break;
        }
        nanosleep(&(const struct timespec){ .tv_nsec = 50000000 }, NULL);
    }
    XCloseDisplay(display);
    if (!ok) fputs(target == None ? "no usable visible 320x240 agentlang window\n" :
                   "agentlang window still exists\n", stderr);
    return ok ? EXIT_SUCCESS : EXIT_FAILURE;
}
