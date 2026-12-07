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

Run `compiler/target/debug/agentlang run examples/render.al --tick-ms 16 --grant window` to draw a four-color sprite. Frames are tightly packed RGBA byte buffers of any size that fits one `Bytes` value, scaled to the current window size. Each window owns a sealed shared-memory arena ([`frame.h`](frame.h)): a frame is copied into it whole and announced with a small fixed-size message, so a native 4K or 8K frame needs neither a large socket packet nor a large stack object. `AGENTLANG_WINDOW_FRAME_BUDGET` (host, bytes per window, default 256 MiB) and `AGENTLANG_WINDOW_PROVIDER_BUDGET` (provider, all windows, default 4 GiB) bound the queued payloads; a full queue returns `-EAGAIN` so the next step can retry, and a frame larger than the whole window budget returns `-ENOSPC`.

The raw window path converts the full source into drawable tiles and updates the complete surface in one call.
On X11 SDL writes to the native framebuffer, and source dimensions are bounded by the payload representation and budgets.
Matching source and drawable dimensions give one-to-one pixels.
For other sizes the renderer samples the full source with nearest-neighbor scaling, including after a resize.
The provider retains the last complete frame and defers queued draws while minimized.

Opening uses the 24-bit resize representation and the limits of the selected display backend.
The provider checks the requested size before showing the window and reports a terminal `ENOTSUP` event when the backend cannot support it.
The provider budget covers the queued arena, retained image, drawable storage and concurrent replacements.

Start the provider with `--trace FILE` to append one JSON line per forwarded event and displayed frame with `CLOCK_MONOTONIC` timestamps; the application benchmark uses them to attribute input-to-visible latency ([stages](../../bench/LINUX-APPLICATIONS.md#game-pipeline-stages)).

Run `sh tests/e2e/linux-language/window.sh` from the repository root to exercise the provider on a virtual X11 display; the test needs Xvfb and XTest development files.
Run `sh tests/e2e/linux-language/render.sh` to check native pixels at 4K, 8K and 9001×257, scaling from a 20001-pixel source, resize redraw, and live editing on private Xvfb.
Run `sh tests/e2e/linux-language/frame-transport.sh` to check 4K and 8K payloads byte for byte, backpressure, recovery and resource release; `make -C providers/window check` runs the transport's unit checks.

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
