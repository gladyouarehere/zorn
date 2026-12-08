# Linux event provider

The event provider packages the `event` imports from [DESIGN.md §10.6.10](../../DESIGN.md#10610-linux-resource-handles-a71) as a C library outside the runtime. Build it on its own with `make -C providers/event`; the host build also incorporates the provider object into `libzorn_rt.a`. The fixed platform registry and `base.zornplatform.json` register its four typed imports. Adding or replacing a provider is an operator-controlled build, not a way for a program or patch to bind arbitrary native symbols. There is no runtime provider discovery or loading. The resulting production host must pass its normal native-stack qualification before it can run a cell.

After `make build-compiler`, run the two projects from the repository root:

```sh
compiler/target/debug/zorn run providers/event/count.zornproj
compiler/target/debug/zorn run providers/event/alias.zornproj
sh tests/e2e/linux-language/ffi.sh
```

Both projects include the same `api.zorn` declarations. They request the `event` and `stdout` capabilities; a launch without `event` is refused before initialization. A declaration with the wrong type or capability is rejected against the platform manifest before a host is invoked. Named libraries cannot declare `extern`, so the declarations belong to the importing program, not a named module.

The host owns each event descriptor. `zorn_event_open` transfers a new nonblocking descriptor to the host even when adoption fails; the returned handle is a value, never a descriptor or pointer. Copies alias the same resource. The provider borrows the descriptor only during an operation and validates its kind and generation every time. Close invalidates all aliases; a stale handle cannot close a replacement. The host resolves close/open ownership at the probation or `exec` commit decision and closes remaining resources on teardown. Checkpoint restore invalidates resource tokens, so a restarted program must open them again. Writes already made to the kernel are not undone by a memory rollback.
