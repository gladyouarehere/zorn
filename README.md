# zorn

Zorn is a programming language that lets you or a coding agent change an app while it runs. The app keeps its state, so you can change how a game works and keep playing from the same spot. Zorn checks each edit before it runs, compiles to C and needs no garbage collector.

## Install

Install Zorn and its agent skill from the repository root.

```sh
make install
./install-skill.sh --all
```

Zorn runs on x86-64 Linux with glibc. Building it requires Rust, a C17 compiler, make, binutils and Python 3. Keep `~/.local/bin` on your `PATH`.

The skill installer covers Claude Code, Codex, OpenCode, Antigravity, Pi, Oh My Pi, Cursor, Windsurf, DeepSeek Harness and the shared `~/.agents/skills` directory. Omit `--all` to install for detected harnesses only.

## Try a live edit

Open your coding agent in the repository and ask it to launch the included 3D scene. The demo needs a Linux display and the SDL2 development files.

> Run the 3D sandbox with `sh examples/sandbox/run.sh` and leave it open.

Walk around with **W/A/S/D**. While the scene is running, give the same agent one more instruction.

> Turn the moving car bright blue.

The car changes color while it drives. Your camera stays where you left it. Close the window to stop the demo. [Scene controls and manual edit commands](examples/sandbox/)

## Learn more

Run `zorn doc` for the language guide or `zorn help` for commands. The [walkthrough](GUIDE.md) covers writing a command-line tool, changing running code and undoing an edit. The [specification](DESIGN.md) describes the language and runtime.

## License

[MIT](LICENSE)
