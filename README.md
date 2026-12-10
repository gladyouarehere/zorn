# zorn

A statically verified programming language where agents change programs while they run · No GC · No undefined behavior · Compiles to C

```console
$ zorn run counter.zorn --detach --paused
started counter-264955 (pid 264955)
$ zorn eval counter 'state.count'
41
```

```console
$ claude "Make the counter count in steps of ten."
$ zorn tick counter
ticks_run: 1
tick: 1
status: paused
$ zorn eval counter 'state.count'
51
```

```console
$ zorn apply counter broken.zorn --base 76e70aa9…
error[E_STR_NOT_STORABLE]: A string literal can only be passed to an in str parameter of a platform import or a text built-in; store text as a String (string_from)
  --> broken.zorn:18:39
   |
18 |     s.count = s.count + s.step_size + "x";
   |                                       ^^^
$ zorn eval counter 'state.count'
51
```

The verifier checks every change before it runs. A change that traps rolls back, and a change to the state type needs a checked migration.

## Install

```sh
make install
```

Needs x86-64 Linux with glibc, Rust, a C17 compiler, make and Python 3. Keep `~/.local/bin` on your `PATH`.

To give agents the [skill](skill/zorn/SKILL.md), add `SKILLS_DIR="$HOME/.claude/skills"` or another skills folder.

## Learn

- `zorn doc` is the language guide. `zorn help` lists the commands.
- [GUIDE.md](GUIDE.md) walks through a command-line tool, a live HTTP server, a game, rollback and migration.
- [examples/](examples/) has complete programs.
- [DESIGN.md](DESIGN.md) is the specification. [HISTORY.md](HISTORY.md) lists the releases.

## License

[MIT](LICENSE)
