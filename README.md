# zorn

Zorn is a systems language that lets you inspect and change a program while it runs. It compiles to C and runs without a garbage collector.

## A running total

Save this as `total.zorn`. The counter starts at zero and adds one on each tick.

```zorn
struct State { total: i64 }

cell counter { state: State; }

fn counter.init() -> State {
    return State { total: 0 };
}

fn counter.step(inout s: State, _dt: f64) -> void {
    s.total += 1;
}
```

Start the counter paused, then advance it by one tick.

```sh
zorn run total.zorn --paused --detach
zorn tick counter
zorn eval counter 'state.total'     # 1
```

Set the total to 100 in the running program. The next step picks up from there.

```sh
zorn exec counter 'state.total = 100;'
zorn tick counter
zorn eval counter 'state.total'     # 101
zorn stop counter
```

## Install

Install Zorn and its agent skill from the repository root.

```sh
make install
./install-skill.sh --all
```

Zorn runs on x86-64 Linux with glibc. Building it requires Rust, a C17 compiler, make, binutils and Python 3. Keep `~/.local/bin` on your `PATH`.

The skill installer covers Claude Code, Codex, OpenCode, Antigravity, Pi, Oh My Pi, Cursor, Windsurf, DeepSeek Harness and the shared `~/.agents/skills` directory. Omit `--all` to install for detected harnesses only.

## Learn more

Run `zorn doc` for the language guide or `zorn help` for commands. The [walkthrough](GUIDE.md) covers writing a command-line tool, changing running code and undoing an edit. The [specification](DESIGN.md) describes the language and runtime.

For syntax highlighting in compatible editors, associate `.zorn` files with the [TextMate grammar](syntaxes/zorn.tmLanguage.json) (`source.zorn`). GitHub counts languages through its own [Linguist registry](https://github.com/github-linguist/linguist/blob/main/lib/linguist/languages.yml).

## License

[MIT](LICENSE)
