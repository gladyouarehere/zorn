# Sandbox pick frontend

From the repository root, build and run against the sandbox host's Unix socket:

```sh
cargo build --release --manifest-path examples/sandbox/pick/frontend/Cargo.toml
examples/sandbox/pick/frontend/target/release/sandbox-pick /path/to/host.sock
```

The frontend prints `{"ready":true}` after preparing `pick`. Send one JSON object per line on stdin, for example `{"frame":1,"x":10,"y":20}`. Each line produces a flushed JSON response: `{"ok":true,"result":...}` or `{"ok":false,"error":{"code":...,"message":...,"details":...}}`. The result is the host's result object; its `value` retains the host's field order. Close stdin to release the prepared unit and exit.

The connection and prepared unit are tied to the original host and generation. If the host changes generation or releases the unit, errors are returned rather than silently preparing a replacement. Restart the frontend to prepare against the new generation. Startup and release failures are written to stderr and exit nonzero.
