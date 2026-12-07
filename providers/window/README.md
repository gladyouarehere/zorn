# Linux window provider

The optional SDL2 display process opens windows outside the core runtime. It needs SDL2 development files and a working local display. Build the compiler and provider, start the provider, then run the example from the repository root:

```sh
make build-compiler
make -C providers/window
providers/window/build/agentlang-window &
compiler/target/debug/agentlang run providers/window/window.al --tick-ms 16 --grant window
```

The example opens an `agentlang` window. Its `window_demo` cell keeps the last input event in state and closes its window on a window-manager close request. Use `agentlang inspect window_demo` or `agentlang state window_demo` from another terminal; stop the cell and provider when finished. Set `AGENTLANG_WINDOW_SOCKET` to the same absolute path for both processes to use a private socket other than `$XDG_RUNTIME_DIR/agentlang-window.sock`.

[DESIGN.md §10.6.16](../../DESIGN.md#10616-linux-windows-and-keyboard-input-a77) specifies input, readiness and resource lifetime; [§10.6.17](../../DESIGN.md#10617-window-frames-a78) specifies drawing. Startup is asynchronous; an open handle does not guarantee that the display accepted the window. Closing the window does not stop the cell.
Use `al_window_watch` with `al_poll_next` and `al_poll_wait` to wake an idle cell without blocking its stack.

Run `compiler/target/debug/agentlang run examples/render.al --tick-ms 16 --grant window` to draw a four-color sprite. Frames are opaque RGBA byte buffers up to 128×128 pixels, scaled to the current window size; a full provider queue returns `-EAGAIN` so the next step can retry.

Run `sh tests/e2e/linux-language/window.sh` from the repository root to exercise the provider on a virtual X11 display; the test needs Xvfb and XTest development files.
Run `sh tests/e2e/linux-language/render.sh` to check rendered pixels, resizing and a live color-rule patch on Xvfb.

Real-window smoke (2026-12-06): the example opened a visible native Wayland window under Hyprland, received the compositor's resize event, and closed on host shutdown. Both the qualified release host and an ASan/UBSan host were exercised. This does not replace the virtual-display input test.

The Linux `al_cli::window_scene` adapter lets a trusted application frontend opt
its own scene into frame picking. `SceneWindow` rasterizes clipped rectangles and
queues the resulting pixels and their optional role and owner bindings together.
The scene renderer fits its source into the drawable with nearest-neighbor
sampling and letterbox bars. The provider records a presentation only after the
window backend accepts the completed surface. The observation channel is local
to the owning frontend and independent of the application's event queue.

The frontend supplies a coherent published base and the renderer's object
lifetimes and typed bindings. Draws from a trial can be displayed without
evidence. The optional view retains at most eight presentations, with at most
128 drawables and 32 KiB of evidence per presentation. Scene sources are at most
128×128 pixels. Closing the window or dropping its view releases the history.
The view applies the caller's window scope before answering a §8.8 query. Use
the exact presentation's transform for a window-coordinate pick and establish
that the selected window was visible. A presentation confirms the provider's
submission to the backend. Establish compositor visibility from the selection context.

Run `sh tests/e2e/linux-language/frame-pick.sh` to exercise the moving rectangle
fixture and compare the selected objects against native X11 pixels.
