# Live particle simulation

Two unit-mass particles move forward one simulation time unit per tick. The world remembers the leader by handle and the follower by an optional handle. The drag patch migrates each live particle, keeping its position and speed and adding a drag fraction of ½ and kinetic energy `speed² / 2`. Each subsequent tick halves the speed before moving. A second patch deliberately sets a negative speed; probation must restore the pre-patch world.

Run the whole demonstration from the repository root:

```sh
make build-compiler
E2E_LIB="$PWD/tests/e2e/lib" sh tests/e2e/live_sim/run.sh
```

To explore by hand, start `compiler/target/debug/zorn run examples/live_sim/sim.zorn --detach --paused --grant log`. Use the returned process ID as the target for `tick ID 1`, then `inspect ID --json`. In a **copy** of `patch_add_drag.zorn`, replace `{{ir_hash}}` with `result.ir_hash` and `{{type_hash:Particle}}` with the key of the `Particle` entry in `result.manifest.types`. Leave the `#` in place. Apply it with `patch ID PATCH_FILE --probation-ticks 0`. The leader is still at 14 immediately after migration; after `tick ID 1`, `eval ID 'state.particles[state.leader].position'` returns 16.

For the negative example, substitute the **new** IR hash in `patch_bad_speed.zorn` and run `patch ID BAD_PATCH_FILE` with default probation. Expect `E_INVARIANT_VIOLATION`; the next tick moves the restored leader to 17. Finish with `stop ID`.

Two other patches target the original `sim.zorn`: `patch_bad_migration.zorn` builds a candidate with negative speeds, which the invariant rejects before activation. `patch_bad_stale_handle.zorn` frees the leader and tries to read it during probation; the host rolls back and the original leader remains accessible.
