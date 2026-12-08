# Linux window provider

The optional SDL2 display process opens windows outside the core runtime. It needs SDL2 development files and a working local display. Build the compiler and provider, start the provider, then run the example from the repository root:

```sh
make build-compiler
make -C providers/window
providers/window/build/zorn-window &
compiler/target/debug/zorn run providers/window/window.zorn --tick-ms 16 --grant window
```

The example opens a `zorn` window. Its `window_demo` cell keeps the last input event in state and closes its window on a window-manager close request. Use `zorn inspect window_demo` or `zorn state window_demo` from another terminal; stop the cell and provider when finished. Set `ZORN_WINDOW_SOCKET` to the same absolute path for both processes to use a private socket other than `$XDG_RUNTIME_DIR/zorn-window.sock`.

[DESIGN.md §10.6.16](../../DESIGN.md#10616-linux-windows-and-keyboard-input-a77) specifies input, readiness and resource lifetime; [§10.6.17](../../DESIGN.md#10617-window-frames-a78) specifies drawing. Startup is asynchronous; an open handle does not guarantee that the display accepted the window. Closing the window does not stop the cell.
Use `zorn_window_watch` with `zorn_poll_next` and `zorn_poll_wait` to wake an idle cell without blocking its stack.

`zorn_window_next` also reports mouse position (kind 6), relative motion (7), button down/up (8/9), wheel (10), and relative-mode results (11). Positions use window pixels, the same coordinate system as resize; a position event precedes each button event. Position, delta and wheel fields are signed 24-bit values: subtract `16777216` from a field at least `8388608`. Wheel values count integral steps, positive right/up. Key event encodings are unchanged.

Declare `extern "C" fn zorn_window_relative(h: Handle<Window>, enabled: bool) caps [window] -> i64;` to request or release relative mouse mode. Zero means the request was queued, not that it succeeded. Read kind 11: `a` is the requested mode and `b` is zero on success or a positive errno, including `ENOTSUP` if the backend refuses. A failed request keeps the previous mode. Relative mode ends on window close; rollback cannot undo an already applied request. See the [event and replay contract](../../DESIGN.md#10617-window-frames-a78-a89).


Run `compiler/target/debug/zorn run examples/render.zorn --tick-ms 16 --grant window` to draw a four-color sprite. Frames are tightly packed RGBA byte buffers of any size that fits one `Bytes` value, scaled to the current window size. Each window owns a sealed shared-memory arena ([`frame.h`](frame.h)): a frame is copied into it whole and announced with a small fixed-size message, so a native 4K or 8K frame needs neither a large socket packet nor a large stack object. `ZORN_WINDOW_FRAME_BUDGET` (host, bytes per window, default 256 MiB) and `ZORN_WINDOW_PROVIDER_BUDGET` (provider, all windows, default 4 GiB) bound the queued payloads; a full queue returns `-EAGAIN` so the next step can retry, and a frame larger than the whole window budget returns `-ENOSPC`.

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
Run `sh tests/e2e/linux-language/window-mouse.sh` to exercise mouse input and relative mode on a private X11 display.
Run `sh tests/e2e/linux-language/render.sh` to check native pixels at 4K, 8K and 9001×257, scaling from a 20001-pixel source, resize redraw, and live editing on private Xvfb.
Run `sh tests/e2e/linux-language/frame-transport.sh` to check 4K and 8K payloads byte for byte, backpressure, recovery and resource release; `make -C providers/window check` runs the transport's unit checks.

Real-window smoke (2026-12-06): the example opened a visible native Wayland window under Hyprland, received the compositor's resize event, and closed on host shutdown. Both the qualified release host and an ASan/UBSan host were exercised. This does not replace the virtual-display input test.

The Linux `zorn_cli::window_scene` adapter lets a trusted application frontend opt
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

For a raw framebuffer window, a trusted frontend can create a `RawFrameView`
channel and pass its provider endpoint to the host as the inherited
`ZORN_WINDOW_OBSERVATION_FD` descriptor. It is consumed by one window open.
`RawFrameEvidence::prepare` takes the RGBA pixels, depth-tested ID plane, per-ID
role bindings and published base from one render. Each ID is either unattributed
or names one object with one or more distinct editable roles. After a successful
submission, associate it with the exact transport sequence using `record_accepted`;
`latest_submission` reports confirmed presentations and their provider sequences.
If the frontend cannot prove which accepted render belongs to that sequence,
including after rollback or a lost confirmation, it must not register the evidence.
Raw pixels alone never establish object IDs. Missing or evicted evidence is
`frame_missed`. Confirmed pixel winners support guarded point edits; their draw
bounds and uniform color remain unknown, so region and color edits are unsupported.

Run `sh tests/e2e/linux-language/frame-pick.sh` to exercise rectangle and raw
frame picking against native X11 pixels, including depth, resize and backpressure.
