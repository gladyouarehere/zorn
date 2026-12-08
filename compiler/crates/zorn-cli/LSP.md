# Zorn language server prototype

`zorn-lsp` is a standalone Language Server Protocol adapter for a local `.zornproj`. It reads and checks the same ordered project and library graph as `zorn check`, including unsaved source buffers supplied by the editor. It does not connect to a running cell or alter a program's IR, capabilities, or runtime.

Build it from the repository root and configure an LSP client to launch it over standard input and output, passing the selected project manifest:

```sh
cargo build --manifest-path compiler/Cargo.toml --release --locked -p zorn-cli --bin zorn-lsp
compiler/target/release/zorn-lsp --project /absolute/path/to/app.zornproj
```

The executable speaks LSP on stdout; the command above is intended to be launched by an editor rather than interactively. `--help` prints its usage. A client should associate the server with `.zorn` files in that project. Select a different manifest by launching a separate instance.

The server publishes the compiler's structured errors and warnings on initialization and after source changes, saves, closes, or watched-file notifications. It supports full-document synchronization, definition lookup, hover, document symbols, and workspace symbols. Function hovers include declared capabilities; checked expression hovers show their inferred type. Definition lookup covers project functions, types, checked struct-field accesses and lexical locals. Symbols and definitions use the compiler's source spans; LSP positions use UTF-16. The diagnostic `data` contains the compiler's details and fixes, including its original byte-based spans.

The prototype checks the complete project on each update and serves requests serially. It requires the manifest and its listed source files to exist on disk: unsaved source buffers overlay those files, but unsaved manifest changes are not loaded. It reads a changed disk file on a save or a `workspace/didChangeWatchedFiles` notification. Malformed source can prevent composition, in which case diagnostics remain available but project navigation is unavailable until it parses again. Navigation returns no location for unresolved or ambiguous names. Incremental text changes, completions, references, renaming, and code actions are not advertised. Protocol messages are limited to 32 MiB.

## Verification and measurement

The compiler gate runs the end-to-end stdio tests and their deterministic transcript fixture:

```sh
make test-compiler
```

The refresh measurement generates exactly 5,000 lines in five source files, with 1,665 small functions and one cell. It alternates a valid edit with a type error, times a full `didChange` send through receipt of every source's diagnostics, and checks that the expected error appears or clears. It includes local pipe, JSON, project loading and compiler work. Run it against a release build:

```sh
python3 compiler/crates/zorn-cli/tests/lsp-bench/refresh.py compiler/target/release/zorn-lsp
```

On 2026-12-08, a release build with Rust 1.100.1 on an x86-64 Intel Core Ultra 7 255H (16 CPUs) produced a median of **38.85 ms** and p95 of **59.92 ms** over 20 refreshes after three warmups; minimum was 33.01 ms and maximum was 82.08 ms. The host was shared with other builds and tests (one-minute load average 73.52 at the end of the run). This is a measurement of this synthetic project on that host, not a latency guarantee.
