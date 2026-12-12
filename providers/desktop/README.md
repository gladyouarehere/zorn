# Linux desktop provider

The desktop provider connects a managed Zorn cell to a compositor or another
trusted desktop anchor. The cell never waits for rendering and never holds a
compositor object: the provider process owns one authenticated
`SOCK_SEQPACKET` connection and pushes bounded event batches. This is the
base-platform provider described in
[DESIGN.md §10.6.23](../../DESIGN.md#10623-linux-desktop-sessions-a112) and
admitted by A112.

The provider is built into the host, not selected by a client. A standalone
`zorn run` and a managed `zornd` host both resolve the same five imports; a
managed cell can use them with `--grant desktop` and cannot load a native
adapter.

## Endpoint

Both the host and the anchor use `--grant desktop` separately; the anchor is a
separate process. The host resolves the endpoint on the first open:

1. `ZORN_DESKTOP_SOCKET`, when set to an absolute path shorter than
   `UNIX_PATH_MAX - 1`;
2. `$ZORN_HOST_RUNTIME_DIR/zorn-desktop.sock`. The host publishes the private
   runtime directory it was started with (the `--socket-dir` of `zorn run` or
   the `--runtime-dir` of `zornd`) in this variable, so a managed host that
   starts with an empty environment can still find an anchor placed in that
   directory;
3. `$XDG_RUNTIME_DIR/zorn-desktop.sock`.

The provider checks the peer's uid on every connection. The anchor must listen
on an absolute path in an owned, private directory and must refuse a path that
already exists.

## Imports

```zorn
struct DesktopSession { unused: u8 }

extern "C" fn zorn_desktop_open() caps [desktop] -> Handle<DesktopSession>;
extern "C" fn zorn_desktop_events(h: Handle<DesktopSession>, inout batch: Bytes, offset: usize, count: usize) caps [desktop] -> i64;
extern "C" fn zorn_desktop_submit(h: Handle<DesktopSession>, in proposal: Bytes, offset: usize, count: usize, epoch: u64) caps [desktop] -> i64;
extern "C" fn zorn_desktop_epoch(h: Handle<DesktopSession>) caps [desktop] -> u64;
extern "C" fn zorn_desktop_close(h: Handle<DesktopSession>) caps [desktop] -> bool;
```

`open` queues a nonblocking connection and returns an invalid handle when the
endpoint is absent, the peer uid differs, or the host's session table is full.
A valid handle means the connection was accepted, not that the anchor has sent
its first packet.

`events` takes at most one complete batch into `batch[offset .. offset+count]`
and returns its byte count. A provider packet is accepted only when the packet
length matches its header exactly; a batch larger than `count` or than the
configured budget is refused with `-ENOSPC` and never truncated. No batch is
ready: `-EAGAIN`. A provider-pushed refusal: its negative errno. A stale or
wrong-kind handle: `-EBADF`. A lost connection: `-EPIPE`. A malformed packet:
`-EPROTO`.

`submit` validates the range, rejects a proposal above
`ZORN_DESKTOP_SUBMIT_BUDGET` or the anchor's announced `limit` with `-ENOSPC`,
and rejects an epoch that differs
from the last epoch published on the session with `-ESTALE`; neither ever
reaches the anchor. Otherwise it queues the proposal and returns `0`. A full
send queue is `-EAGAIN`. The call does not wait for the anchor. A refusal the
anchor decides later (for example a proposal that fails its own schema check)
arrives as a status packet and is returned by the next `events` call.

`epoch` returns the last release epoch observed in a `HELLO` or `BATCH` packet,
or `0` before the first one. It never blocks and never asks the anchor.

`close` queues a close notice, closes the descriptor and releases its resource
slot. Copies alias one session; a restarted or checkpoint-restored cell must
open a new one.

## Retained-candidate trials

A host retained candidate (`stage`/`publish`, DESIGN.md §7.3) runs its bounded
replay on a private state clone that still names the live generation's handles.
The provider therefore never touches its endpoint during a trial. While
`zorn_host_trial_active(ctx)` holds:

- `open` returns an invalid handle without creating a socket;
- `events` returns only the replay batches supplied with the current private replay
  request, in order, and `-EAGAIN` when none remain; it never reads the live
  session;
- `submit` records the proposal through `zorn_host_trial_submit` as bounded
  trial output and returns `0` (or `-ENOSPC` when the output budget is full);
  nothing reaches the anchor;
- `epoch` returns the pinned trial epoch, not the live session's epoch;
- `close` returns `true` without closing the live session.

On the private host control channel, negotiate `zorn.trial/v1` with
`trial_protocol` and use the packet object described in [DESIGN §7.3](../../DESIGN.md#73-atomic-swap-state-machine).
`trial_output` returns the ordered, exact proposals from `stage` or the latest
successful `catch_up`. Each pass has its own ID and cursor. Exceeding an input,
output or provider buffer budget invalidates the pass. A binary publish never
runs another trial or forwards the captured bytes to the anchor. The supervisor
validates and routes the selected proposal separately.

## Budgets and protocol

`ZORN_DESKTOP_BATCH_BUDGET` (host, bytes per `events` call, default 64 KiB) and
`ZORN_DESKTOP_SUBMIT_BUDGET` (host, bytes per proposal, default 256 KiB) are
capped at 1 MiB. A malformed or zero value keeps the default. The socket send
buffer is sized for one maximum proposal, so a busy anchor yields `-EAGAIN`,
not a partial send.

Packets are one fixed 32-byte header (`type`, `status`, `len`, `protocol`,
`epoch`, `limit`) plus at most one budget-sized payload. The anchor pushes:

- `HELLO` (`{protocol, epoch, limit}`, no payload) after accepting a session;
  `limit` is the largest proposal it accepts and becomes the host's effective
  submit bound (0 leaves the configured budget in force);
- one `BATCH` per available world-event batch (`{protocol, epoch, len}` plus
  `len` bytes; `len` is at least 1);
- a `STATUS` (`{status < 0}`) when it refuses a queued proposal.

The host sends `SUBMIT` (header plus the exact proposal bytes) and `CLOSE`.
Any other packet, a protocol mismatch, a length mismatch, or a truncated
header is `-EPROTO`. The payload is the shared Sturm `world.events`,
`scene.submit` or other delegated-contract bytes; Zorn transports them
opaquely and the anchor validates their schema.

## Qualification

`runtime/tests/test_desktop.c` runs the packet codec and both refusal paths
against a mock anchor. The catalog is checked by `print_platform` +
`cmp platform/base.zornplatform.json` in `make -C runtime test`, and
`runtime/qualification/check.py` must still bound `zorn_desktop_open`..`close`
within H, which is why endpoint resolution runs in the host, not on a cell
stack. The end-to-end managed acceptance (mock anchor, standalone host,
sandboxed build and delegated stream) lives in the Sturm repository under
`integration/zorn/provider/`.
