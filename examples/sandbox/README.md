# Sandbox

An original, live-editable 3D scene rendered in Zorn on the CPU. The renderer uses
`stdlib/math3d` and the window provider; no assets or native graphics engine are
needed. From the repository root, with the Rust and C toolchains, SDL2 development
files and a Linux display available, run:

```sh
sh examples/sandbox/run.sh
```

The command builds the toolchain and provider as needed. Closing the window stops
the cell and provider. The launcher prints a private `ZORN_RUNTIME_DIR`; export it
in another terminal while the scene is running to inspect and edit `sandbox`.

| Keys | Camera |
| --- | --- |
| W / S | Move forward / backward |
| A / D | Move left / right |
| Left / Right | Turn left / right |
| Up / Down | Look up / down |
| R / F | Move up / down |

Hold a key for continuous movement. Camera velocity eases in and out. The car
and person follow paths, and the sky and sun change with `world.time_of_day`.
Resize the window freely; the 320×180 internal frame scales to fit.

The named entities and shared materials are ordinary live state. For example:

```sh
./compiler/target/debug/zorn state sandbox --path world --json
./compiler/target/debug/zorn exec sandbox 'state.world.materials.car.base_color = math3d::Vec3 { x: 0.1, y: 0.4, z: 0.9 };'
```

Both trees share `world.materials.trunk` and `world.materials.leaves`. Change
an entity's `material` to select another shared material, or set its
`material_override` to `Some(Material { base_color: math3d::Vec3 { x: 0.8, y: 0.6, z: 0.2 }, emissive: 0.0 })`
to change that instance alone. Source edits
can be applied to the live project with the usual `zorn apply` workflow.

`zorn call sandbox visible FRAME` lists depth-tested regions, and
`zorn call sandbox pick FRAME X Y` identifies one pixel's object and property
paths. `FRAME` is the current `frames` state value; older values return
`Stale`. Names and paths are UTF-8 bytes in the result, with additional name
pages available from `pick_name`. These entries describe the last frame accepted
into the window queue, not a confirmed presentation; they do not enable guarded
visual edits.

Import the original OBJ assets into the running scene as described in
[model/README.md](model/README.md); they use the same frame-picking entries.

Run the private-display acceptance test with:

```sh
sh tests/e2e/linux-language/sandbox.sh
```

## Measured performance

On an Intel Core Ultra 7 255H with Linux 7.3.6 and GCC 16.2.1, the
private-Xvfb acceptance test measured the default 320×180 view at a median
step time of 1.244 ms and a p95/max of 2.461 ms (10 steps after 3 warmups).
With a 16 ms scheduled tick, the provider traced 188 complete presentations
in 3 seconds after 1 second of warmup: 62.67 displayed frames per second.
These are measurements on that host, not a guarantee for other machines.
