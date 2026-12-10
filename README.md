# zorn

Zorn is a systems programming language for changing a program while it runs. You can replace an HTTP handler while its server keeps the listening socket, the requests already in flight and the count of requests served.

Zorn compiles to C and runs without a garbage collector. Its unit of live update is a *cell*, which owns typed state and exposes functions that operate on it. A coding agent can read the running cell’s source, inspect its state and submit a patch against the exact version it inspected. The CLI provides structured diagnostics through `--json`.

## Install

Zorn supports x86-64 Linux with glibc. Install from the repository root using Rust, a C17 compiler, make, binutils and Python 3.

```sh
make install
```

Keep `~/.local/bin` on your `PATH`. To register the bundled [Zorn skill](skill/zorn/SKILL.md) with an agent, pass its skills directory to the installer, for example `make install SKILLS_DIR="$HOME/.claude/skills"`.

## Change a running HTTP server

Run these commands from the repository root with `curl` and `jq` installed. Start the server with permission to use TCP and wait for I/O, then ask the running cell which port it opened.

```sh
zorn run examples/http-server.zornproj --grant tcp,poll --detach
port=$(zorn eval http_server 'state.port')
curl -fsS "http://127.0.0.1:$port/"      # ok
```

The [handler patch](examples/http-server/handler.zorn) replaces one function. Fill in the hash of the code it should replace. If someone else changes that code first, Zorn rejects the stale patch.

```sh
base=$(zorn inspect http_server --brief --json | jq -r .result.ir_hash)
patch=$(mktemp --suffix=.zorn)
sed "s/{{ir_hash}}/$base/" examples/http-server/handler.zorn > "$patch"
zorn patch http_server "$patch"

curl -fsS "http://127.0.0.1:$port/"      # live
zorn eval http_server 'state.requests'   # 2
zorn stop http_server
rm "$patch"
```

Zorn verifies the patch and swaps code between calls into the cell. This handler keeps the same state layout. An edit that changes the state type must supply a migration. If the migration traps, the previous code and state stay active. The server’s end-to-end test holds a request open across both a handler change and a state migration. [Read the test](tests/e2e/linux-language/server.sh).

## Working with Zorn

- **Write a program.** Run `zorn doc` for the language guide, `zorn doc functions <filter>` to look up an API, or `zorn explain <code>` to understand a diagnostic.
- **Roll back an edit or restore a checkpoint.** The guide walks through code rollback, snapshot rollback and restarting from a durable store. [Follow the walkthrough](GUIDE.md#quickstart).
- **Repair a live fault.** Inspect the job that parked a running processor, correct its input and resume the queue. [Job processor](examples/job-processor/).
- **Understand the guarantees.** The specification defines ownership, capabilities, traps and the live-update protocol. [Language design](DESIGN.md) · [Release history](HISTORY.md).

## License

[MIT](LICENSE)
