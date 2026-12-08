# Patch a running counter

From the repository root, build with `make` on a supported host. Run this shell block from the same directory (requires `jq`). The counter starts paused at 41. Zero probation ticks make each change visible separately from the next tick.

```sh
(
set -eu
zorn=./compiler/target/debug/zorn
example=examples/counter
tmp=$(mktemp -d)
id=
trap '[ -z "$id" ] || "$zorn" stop "$id" --json; rm -rf "$tmp"' EXIT
export ZORN_RUNTIME_DIR="$tmp/rt"
mkdir -m 700 "$ZORN_RUNTIME_DIR"
started=$("$zorn" run "$example/counter.zorn" --paused --detach --json)
id=$(printf '%s' "$started" | jq -er .result.id)

# Read the running source and pin the code-only patch to that generation.
"$zorn" source "$id" --json
live=$("$zorn" inspect "$id" --brief --json)
base=$(printf '%s' "$live" | jq -er .result.ir_hash)
sed "s/{{ir_hash}}/$base/g" "$example/patch_code_only.zorn" > "$tmp/code.zorn"
"$zorn" patch "$id" "$tmp/code.zorn" --probation-ticks 0 --json
"$zorn" tick "$id" 1 --json
"$zorn" state "$id" --json            # count: 43 instead of 42

# Take both migration anchors from one inspection of the new generation.
live=$("$zorn" inspect "$id" --brief --json)
base=$(printf '%s' "$live" | jq -er .result.ir_hash)
old=$(printf '%s' "$live" | jq -er .result.state_type_hash)
sed -e "s/{{ir_hash}}/$base/g" -e "s/{{type_hash:CounterState}}/$old/g" \
    "$example/patch_v2_migrate.zorn" > "$tmp/migrate.zorn"
"$zorn" patch "$id" "$tmp/migrate.zorn" --probation-ticks 0 --json
"$zorn" state "$id" --json            # count: 43, step_size: 1, multiplier: 2
"$zorn" tick "$id" 1 --json
"$zorn" state "$id" --json            # count: 45
)
```

`..old` copies the existing `count` and `step_size`; the new initializer does not run during migration. If another writer changes the program after `inspect`, the base hash is stale. Read the new source and review the patch before trying again.

## Edit it from one interactive session

`zorn repl` attaches to the running counter and reads one command per line ([DESIGN.md §8.6.1](../../DESIGN.md#861-interactive-session-zorn-repl-a64)). Start the counter from a copy you are going to edit, then attach with that file. The session refuses to start if the file is not the running program.

```sh
cp examples/counter/counter.zorn /tmp/counter.zorn
./compiler/target/debug/zorn run /tmp/counter.zorn --paused --detach
./compiler/target/debug/zorn repl counter /tmp/counter.zorn
```

```text
counter> state.count
41
counter> :tick 2
ticks_run: 2
tick: 2
status: paused
counter> state.cout
error[E_UNKNOWN_FIELD]: CounterState has no field cout
  --> <eval>:1:7
  ...
counter> state.count + 1
44
```

Now change `counter.step` in `/tmp/counter.zorn` in your editor, for example to `s.count = s.count + s.step_size * 10;`, and add an entry:

```text
fn counter.add(inout s: CounterState, n: i64) -> i64 {
    s.count = s.count + n;
    return s.count;
}
```

```text
counter> :apply --probation-ticks 0
committed generation 2 (from 1): #… → #…
counter> state.count
43
counter> :call add 5
48
counter> :tick
...
counter> state.count
58
counter> :quit
```

The count survives the edit: a code-only patch keeps the state. `:apply` always derives the patch against the program the session last saw. If someone else changes the running program meanwhile, it reports `E_PATCH_STALE_BASE` and changes nothing; `:source /tmp/counter.zorn` writes the live program to your file and rebases the session. Then make your edit again. `:help` lists the other commands. With `--json`, the session prints one envelope at the end with an entry for every line.
