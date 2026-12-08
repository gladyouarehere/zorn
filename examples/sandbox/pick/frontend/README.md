# Sandbox pick frontend

From the repository root, build and run against the sandbox host's Unix socket:

```sh
cargo build --release --manifest-path examples/sandbox/pick/frontend/Cargo.toml
examples/sandbox/pick/frontend/target/release/sandbox-pick /path/to/host.sock
```

The frontend prints `{"ready":true}` after preparing `pick`. Send one JSON object per line on stdin, for example `{"frame":1,"x":10,"y":20}`. Each line produces a flushed JSON response: `{"ok":true,"result":...}` or `{"ok":false,"error":{"code":...,"message":...,"details":...}}`. The result is the host's result object; its `value` retains the host's field order. Close stdin to release the prepared unit and exit.

The connection and prepared unit are tied to the original host and generation. If the host changes generation or releases the unit, errors are returned rather than silently preparing a replacement. Restart the frontend to prepare against the new generation. Startup and release failures are written to stderr and exit nonzero.

The `sandbox_pick::Capture` library is a separate launch path for a trusted frontend.
Call `Capture::spawn(&mut command)` to launch the host before it opens
the raw window. It creates a sealed-size private mailbox and a private observation
channel, passes their actual descriptor numbers as `ZORN_WINDOW_CAPTURE_FD` and
`ZORN_WINDOW_OBSERVATION_FD`, and clears close-on-exec on the host side only.
The host (including any launcher it uses) must preserve both descriptors until the
first intended raw window opens; no other raw window may consume the observation
channel. Do not reuse the `Command` after launching.

After connecting to the host, the caller must verify the renderer and schema, then
explicitly call `reattest` with its complete published `Base`. Call
`collect(&current_base, bindings)` while the host ticks. The callback
receives the original raster ID and immutable captured metadata; it supplies checked
lifetimes and typed owner bindings, returns `Some(None)` for explicitly unattributed
pixels, or `None` to discard the observation. Sky is original ID zero, not
background. No owners are inferred from live state. `latest` returns the newest
retained presentation with matching captured evidence; it may no longer be on
screen. A selection must identify a presentation the client actually observed.
`snapshot` and `query` recheck the provider before exposing evidence. A caller
can clone a confirmed snapshot for its own records, but must revalidate current
owners before editing.
If the current base changes, capture is disabled until explicit `reattest` after
the caller verifies the new renderer. Missing slots, lost channels, evictions and
unconfirmed submissions are intentionally missed, never replaced with a nearby frame.
