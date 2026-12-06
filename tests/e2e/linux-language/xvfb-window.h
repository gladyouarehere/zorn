#ifndef AGENTLANG_TEST_XVFB_WINDOW_H
#define AGENTLANG_TEST_XVFB_WINDOW_H

#include <X11/Xlib.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static int xvfb_x_error;

static int xvfb_handle_x_error(Display *display, XErrorEvent *event)
{
    (void)display;
    (void)event;
    xvfb_x_error = 1;
    return 0;
}

static void xvfb_install_error_handler(void)
{
    xvfb_x_error = 0;
    XSetErrorHandler(xvfb_handle_x_error);
}

/* Each caller has checked the private Xvfb's peer PID. SDL may destroy a temporary window
 * between XQueryTree and XFetchName. Hold the server only for this snapshot of its root
 * children, then release it before polling, injecting input or sampling pixels. */
static Window find_xvfb_window(Display *display, Window target, int width, int height)
{
    Window root, parent, *children = NULL, found = None;
    unsigned int count = 0;
    xvfb_x_error = 0;
    XGrabServer(display);
    Status ok = XQueryTree(display, DefaultRootWindow(display), &root, &parent, &children, &count);
    for (unsigned int i = 0; ok && i < count && found == None; ++i) {
        Window child = children[i];
        if (target != None) {
            if (child == target) found = child;
            continue;
        }
        char *title = NULL;
        XWindowAttributes attrs;
        xvfb_x_error = 0;
        if (XFetchName(display, child, &title) && !xvfb_x_error && title && strcmp(title, "agentlang") == 0 &&
            XGetWindowAttributes(display, child, &attrs) && !xvfb_x_error && attrs.map_state == IsViewable &&
            (!width || (attrs.width == width && attrs.height == height)))
            found = child;
        if (title) XFree(title);
    }
    XUngrabServer(display);
    XFlush(display);
    if (children) XFree(children);
    if (!ok) {
        fputs("cannot query Xvfb windows\n", stderr);
        exit(EXIT_FAILURE);
    }
    return found;
}

#endif
