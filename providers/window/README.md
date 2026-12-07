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

Start the provider with `--trace FILE` to append one JSON line per forwarded event and displayed frame with `CLOCK_MONOTONIC` timestamps; the application benchmark uses them to attribute input-to-visible latency ([stages](../../bench/LINUX-APPLICATIONS.md#game-pipeline-stages)).

Run `sh tests/e2e/linux-language/window.sh` from the repository root to exercise the provider on a virtual X11 display; the test needs Xvfb and XTest development files.
Run `sh tests/e2e/linux-language/render.sh` to check rendered pixels, resizing and a live color-rule patch on Xvfb.

Real-window smoke (2026-12-06): the example opened a visible native Wayland window under Hyprland, received the compositor's resize event, and closed on host shutdown. Both the qualified release host and an ASan/UBSan host were exercised. This does not replace the virtual-display input test.
