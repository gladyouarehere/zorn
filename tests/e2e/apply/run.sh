#!/bin/sh
. "${E2E_LIB:-../lib}/common.sh"
e2e_init

live_fingerprint() {
    zr inspect "$1" --brief
    assert_exit 0
    for field in ir_hash generation tick; do
        json_field "$ZORN_OUT" "result.$field" || return 1
    done
    zr state "$1"
    assert_exit 0
    json_field "$ZORN_OUT" result.value || return 1
    zr history "$1"
    assert_exit 0
    json_field "$ZORN_OUT" result.entries
}

remember_live() {
    before=$(live_fingerprint "$first") || e2e_fail 'reading live generation'
}

assert_unchanged() {
    after=$(live_fingerprint "$first") || e2e_fail 'reading live generation'
    [ "$after" = "$before" ] || e2e_fail "$1 changed the live generation, state or history"
}

source_to() {
    "$ZORN" source "$1" > "$2" || e2e_fail "reading source from $1"
}

checked_hash() {
    zr check "$1"
    assert_exit 0
    json_field "$ZORN_OUT" result.ir_hash
}

assert_state() {
    zr state "$1" --path "$2"
    assert_exit 0
    assert_field "$ZORN_OUT" result.value "$3"
}

migration_fix() {
    printf '%s' "$ZORN_OUT" | python3 -c '
import json, sys
fixes = [f["replacement"] for d in json.load(sys.stdin)["diagnostics"]
         if d["code"] == sys.argv[1] for f in d["fixes"]
         if f["replacement"].lstrip().startswith("patch ")]
if len(fixes) != 1:
    sys.exit(f"expected one reusable migration patch, got {fixes!r}")
sys.stdout.write(fixes[0])
' "$1" > "$2" || e2e_fail "missing migration fix for $1: $ZORN_OUT"
}

assert_conversion() {
    printf '%s' "$ZORN_OUT" | python3 -c '
import json, sys
plan = json.load(sys.stdin)["result"]["migration"]["plan"]
if not any((s["from_type"], s["to_type"], s["kind"]) == (sys.argv[1], sys.argv[1], sys.argv[2])
           for s in plan):
    sys.exit(f"expected {sys.argv[2]} conversion of {sys.argv[1]} in {plan!r}")
' "$1" "$2" || e2e_fail "missing migration conversion: $ZORN_OUT"
}

e2e_start counter.zorn --paused
first=$E2E_ID
base_source=$E2E_TMP/base.zorn
zr source counter
assert_exit 0
original=$(json_field "$ZORN_OUT" result.ir_hash)
original_prefix=$(printf '%.8s' "$original")
source_to counter "$base_source"
[ "$(checked_hash "$base_source")" = "$original" ] || e2e_fail 'source does not reproduce base hash'

# Two editors start at the same source. The first removes a helper and the last invariant,
# changes step, and puts a new helper first; a patch merge instead appends the new helper.
sed 's/s\.count + s\.step_size/s.count + 2 * s.step_size/' "$base_source" > "$E2E_TMP/second-edit.zorn"
sed -e '/^[[:space:]]*invariant:/d' -e '/^fn legacy(/,$d' \
    -e 's/s\.count + s\.step_size/s.count + increment(s.step_size)/' \
    "$base_source" > "$E2E_TMP/edited-body.zorn"
cat > "$E2E_TMP/helper.zorn" <<'ZORN'
fn increment(step: i64) -> i64 {
    return step * 3;
}
ZORN
cat "$E2E_TMP/helper.zorn" "$E2E_TMP/edited-body.zorn" > "$E2E_TMP/edited.zorn"
cat "$E2E_TMP/edited-body.zorn" "$E2E_TMP/helper.zorn" > "$E2E_TMP/merge-order.zorn"
merge_hash=$(checked_hash "$E2E_TMP/merge-order.zorn") || exit 1
edited_hash=$(checked_hash "$E2E_TMP/edited.zorn") || exit 1
[ "$merge_hash" != "$edited_hash" ] || e2e_fail 'order must affect the edited hash'

zr tick counter 4
assert_exit 0
assert_state counter count 4
remember_live
zr apply counter "$E2E_TMP/edited.zorn"
assert_exit 2
assert_field "$ZORN_OUT" error.code E_APPLY_BASE_REQUIRED
assert_field "$ZORN_OUT" error.details.ir_hash "$original"

# Without a migration, identical source and a pure reorder are both no-ops.
{
    sed -n '/^fn legacy(/,$p' "$base_source"
    sed '/^fn legacy(/,$d' "$base_source"
} > "$E2E_TMP/reordered.zorn"
for source in "$base_source" "$E2E_TMP/reordered.zorn"; do
    zr apply counter "$source" --base "#$original"
    assert_exit 1
    assert_field "$ZORN_OUT" error.code E_PATCH_NOOP
done

zr inspect "$first" --brief
assert_exit 0
state_hash=$(json_field "$ZORN_OUT" result.state_type_hash)
repair=$E2E_TMP/repair.zorn
cat > "$repair" <<ZORN
patch counter base #$original {
    migrate CounterState#$state_hash -> CounterState (old) {
        return CounterState { count: old.count + 7, ..old };
    }
}
ZORN
emitted_repair=$E2E_TMP/emitted-repair.zorn
zr apply "$first" "$E2E_TMP/reordered.zorn" --base "#$original" --migrate "$repair" \
    --dry-run --emit-patch "$emitted_repair"
assert_exit 0
assert_field "$ZORN_OUT" result.ir_hash "$original"
assert_field "$ZORN_OUT" result.reordered true
assert_conversion CounterState user
assert_unchanged 'dry-run repair or no-op edit'

# These edits check as a complete program but cannot be expressed as a patch.
unsupported=$E2E_TMP/unsupported.patch.zorn
sed '/^cell counter /i\/// Documentation for this cell.' "$base_source" > "$E2E_TMP/cell_comments.zorn"
{ cat "$base_source"; printf '%s\n' '// File footer'; } > "$E2E_TMP/file_footer.zorn"
sed '/^    caps: \[\];$/d' "$base_source" > "$E2E_TMP/caps_members.zorn"
for edit in cell_comments file_footer caps_members; do
    edited=$E2E_TMP/$edit.zorn
    zr check "$edited"
    assert_exit 0
    zr apply counter "$edited" --base "#$original" --dry-run --emit-patch "$unsupported"
    assert_exit 1
    assert_field "$ZORN_OUT" error.code E_APPLY_UNREPRESENTABLE
    diagnostic=$(printf '%s' "$ZORN_OUT" | python3 -c '
import json, sys
print(json.dumps(next(d for d in json.load(sys.stdin)["diagnostics"]
                      if d["code"] == "E_APPLY_UNREPRESENTABLE")))
') || e2e_fail "missing apply diagnostic: $ZORN_OUT"
    assert_field "$diagnostic" details.edit "$edit"
    assert_field "$diagnostic" span.file "$edited"
    if [ "$edit" = file_footer ]; then
        line=$(($(wc -l < "$edited") + 1))
    else
        line=$(grep -n '^cell counter ' "$edited" | cut -d: -f1)
    fi
    assert_field "$diagnostic" span.line "$line"
    [ ! -e "$unsupported" ] || e2e_fail 'unrepresentable edit emitted a patch'
done
assert_unchanged 'unrepresentable source edits'

emitted=$E2E_TMP/dry-run.patch.zorn
zr apply counter "$E2E_TMP/edited.zorn" --base "#$original" --dry-run --emit-patch "$emitted" --grant log
assert_exit 0
assert_field "$ZORN_OUT" result.changed '["counter.step"]'
assert_field "$ZORN_OUT" result.added '["increment"]'
assert_field "$ZORN_OUT" result.removed '["legacy"]'
assert_field "$ZORN_OUT" result.reordered true
assert_field "$ZORN_OUT" result.ir_hash "$merge_hash"
assert_unchanged 'dry-run or rejected edit'
zr fmt "$emitted" --check
assert_exit 0
grep -Eq '^[[:space:]]*remove invariants;$' "$emitted" || e2e_fail 'emitted patch inherited the last invariant'

zr apply counter "$E2E_TMP/edited.zorn" --base "#$original_prefix" --grant log \
    --probation-ticks 2 --deadline-ms 1000 --snapshot full --note 'edited step' \
    --emit-patch "$E2E_TMP/committed.patch.zorn"
assert_exit 0
assert_field "$ZORN_OUT" result.ir_hash "$merge_hash"
assert_field "$ZORN_OUT" result.probation_ticks 2
cmp -s "$emitted" "$E2E_TMP/committed.patch.zorn" || e2e_fail 'dry-run and committed patches differ'
assert_state counter count 10
zr tick counter 1
assert_exit 0
assert_state counter count 13
zr inspect counter --brief
assert_exit 0
assert_field "$ZORN_OUT" result.caps.granted '["log"]'
zr history counter
assert_exit 0
assert_field "$ZORN_OUT" result.entries.1.note 'edited step'

remember_live
zr apply counter "$E2E_TMP/second-edit.zorn" --base "#$original_prefix"
assert_exit 1
assert_field "$ZORN_OUT" error.code E_PATCH_STALE_BASE
assert_field "$ZORN_OUT" error.details.expected "$merge_hash"
assert_field "$ZORN_OUT" error.details.actual "$original_prefix"
zr apply "$first" "$base_source" --base "#$original" --migrate "$repair" --probation-ticks 0
assert_exit 1
assert_field "$ZORN_OUT" error.code E_PATCH_STALE_BASE
# Staleness wins even if the edited source cannot be read.
zr apply counter "$E2E_TMP/nonexistent.zorn" --base "#$original" --dry-run
assert_exit 1
assert_field "$ZORN_OUT" error.code E_PATCH_STALE_BASE
zr apply counter "$E2E_TMP/second-edit.zorn"
assert_exit 2
assert_field "$ZORN_OUT" error.code E_APPLY_BASE_REQUIRED
assert_field "$ZORN_OUT" error.details.ir_hash "$merge_hash"
assert_unchanged 'stale or unanchored edit'

# The emitted patches are ordinary patches. Compare repair submission through both commands
# without probation, so a change of seven proves that each commit runs the repair once.
e2e_start counter.zorn --paused
replay=$E2E_ID
zr patch "$replay" "$emitted_repair" --probation-ticks 0
assert_exit 0
assert_field "$ZORN_OUT" result.ir_hash "$original"
assert_field "$ZORN_OUT" result.new_gen 2
assert_field "$ZORN_OUT" result.migrated true
assert_state "$replay" count 7

zr apply "$replay" "$base_source" --base "#$original" --migrate "$repair" --probation-ticks 0
assert_exit 0
assert_field "$ZORN_OUT" result.ir_hash "$original"
assert_field "$ZORN_OUT" result.new_gen 3
assert_field "$ZORN_OUT" result.migrated true
assert_field "$ZORN_OUT" result.reordered false
assert_state "$replay" count 14

zr apply "$replay" "$E2E_TMP/reordered.zorn" --base "#$original" --migrate "$repair" --probation-ticks 0
assert_exit 0
assert_field "$ZORN_OUT" result.ir_hash "$original"
assert_field "$ZORN_OUT" result.new_gen 4
assert_field "$ZORN_OUT" result.migrated true
assert_field "$ZORN_OUT" result.reordered true
assert_state "$replay" count 21

zr patch "$replay" "$emitted" --grant log
assert_exit 0
assert_field "$ZORN_OUT" result.ir_hash "$merge_hash"
source_to "$first" "$E2E_TMP/current.zorn"
source_to "$replay" "$E2E_TMP/replayed.zorn"
cmp -s "$E2E_TMP/current.zorn" "$E2E_TMP/replayed.zorn" || e2e_fail 'replayed source differs'
[ "$(checked_hash "$E2E_TMP/current.zorn")" = "$merge_hash" ] || e2e_fail 'live source does not round-trip in merge order'
e2e_stop "$replay"

# A comment on an unchanged statement still produces a new generation (without migrating).
sed '/^    s\.count =/i\    // Keep counting after the swap.' "$E2E_TMP/current.zorn" > "$E2E_TMP/comment.zorn"
comment_hash=$(checked_hash "$E2E_TMP/comment.zorn") || exit 1
[ "$comment_hash" != "$merge_hash" ] || e2e_fail 'comment edit must change the hash'
zr apply "$first" "$E2E_TMP/comment.zorn" --base "#$merge_hash" --dry-run --emit-patch "$E2E_TMP/comment.patch.zorn"
assert_exit 0
assert_field "$ZORN_OUT" result.ir_hash "$comment_hash"
zr fmt "$E2E_TMP/comment.patch.zorn" --check
assert_exit 0
zr apply "$first" "$E2E_TMP/comment.zorn" --assume-current --snapshot none --probation-ticks 0
assert_exit 0
assert_field "$ZORN_OUT" result.changed '["counter.step"]'
assert_field "$ZORN_OUT" result.reordered false
assert_field "$ZORN_OUT" result.ir_hash "$comment_hash"
assert_field "$ZORN_OUT" result.migrated false
assert_state "$first" count 13
source_to "$first" "$E2E_TMP/current.zorn"
cmp -s "$E2E_TMP/comment.zorn" "$E2E_TMP/current.zorn" || e2e_fail 'live source differs from the comment edit'

# Moving an active enum variant's discriminant needs a derived migration, not a file.
zr inspect "$first" --brief
assert_exit 0
before_enum=$(json_field "$ZORN_OUT" result.state_type_hash)
sed '/^    Waiting,/i\    Paused,' "$E2E_TMP/current.zorn" > "$E2E_TMP/enum.zorn"
zr apply "$first" "$E2E_TMP/enum.zorn" --base "#$comment_hash" --probation-ticks 0
assert_exit 0
assert_field "$ZORN_OUT" result.migrated true
assert_conversion Phase derived-enum
migration_base=$(json_field "$ZORN_OUT" result.ir_hash)
from_hash=$(json_field "$ZORN_OUT" result.state_type_hash)
assert_state "$first" phase Running
assert_state "$first" count 13
source_to "$first" "$E2E_TMP/current.zorn"

# A changed cell is not a patch. An incompatible root conversion generates a deliberately
# incomplete migration file: the exact file fails until its missing values are supplied.
sed -e 's/^cell counter /cell other /' -e 's/^fn counter\./fn other./' "$E2E_TMP/current.zorn" > "$E2E_TMP/other.zorn"
zr apply "$first" "$E2E_TMP/other.zorn" --base "#$migration_base"
assert_exit 1
assert_field "$ZORN_OUT" error.code E_PATCH_CELL_MISMATCH

root_edit=$E2E_TMP/root-edit.zorn
root_skeleton=$E2E_TMP/root-skeleton.zorn
root_fix=$E2E_TMP/root-fix.zorn
sed -e 's/^    step_size: i64,/    step_size: i32,\n    limit: i64,/' \
    -e 's/step_size: 1,/step_size: 1, limit: 99,/' \
    -e 's/increment(s\.step_size)/increment(cast<i64>(s.step_size))/' \
    "$E2E_TMP/current.zorn" > "$root_edit"
remember_live
zr apply "$first" "$root_edit" --base "#$migration_base"
assert_exit 1
assert_field "$ZORN_OUT" error.code E_PATCH_MISSING_MIGRATE
migration_fix E_PATCH_MISSING_MIGRATE "$root_skeleton"
grep -Fq "migrate CounterState#$from_hash -> CounterState (old)" "$root_skeleton" || e2e_fail 'migration fix did not anchor the old state layout'
for field in step_size limit; do
    grep -Eq "^[[:space:]]*//.*$field" "$root_skeleton" || e2e_fail "migration fix did not name $field"
done
grep -Fq '..old' "$root_skeleton" || e2e_fail 'migration fix omitted how to carry unchanged fields'
zr apply "$first" "$root_edit" --base "#$migration_base" --migrate "$root_skeleton"
assert_exit 1
assert_field "$ZORN_OUT" error.code E_MISSING_FIELD

sed 's/return CounterState {/return CounterState { step_size: cast<i32>(old.step_size), limit: 50,/' \
    "$root_skeleton" > "$root_fix"
sed 's/^patch counter /patch other /' "$root_fix" > "$E2E_TMP/wrong-cell.zorn"
sed "/^patch counter /s/#$migration_base/#$original/" "$root_fix" > "$E2E_TMP/wrong-base.zorn"
sed '/^patch counter /a\    fn extra() -> i64 { return 1; }' "$root_fix" > "$E2E_TMP/mixed.zorn"
for invalid in "$E2E_TMP/wrong-cell.zorn" "$E2E_TMP/wrong-base.zorn" "$E2E_TMP/mixed.zorn" "$base_source"; do
    zr apply "$first" "$root_edit" --base "#$migration_base" --migrate "$invalid"
    assert_exit 1
    assert_field "$ZORN_OUT" error.code E_APPLY_MIGRATE_FILE
done
sed "s/CounterState#$from_hash/CounterState#$before_enum/" "$root_fix" > "$E2E_TMP/wrong-type.zorn"
zr apply "$first" "$root_edit" --base "#$migration_base" --migrate "$E2E_TMP/wrong-type.zorn"
assert_exit 1
assert_field "$ZORN_OUT" error.code E_PATCH_HASH_MISMATCH
assert_unchanged 'failed migration check'

zr apply "$first" "$root_edit" --base "#$migration_base" --migrate "$root_fix" --probation-ticks 0
assert_exit 0
assert_field "$ZORN_OUT" result.migrated true
assert_conversion CounterState user
nested_base=$(json_field "$ZORN_OUT" result.ir_hash)
assert_state "$first" limit 50
assert_state "$first" step_size 1
assert_state "$first" count 13
source_to "$first" "$E2E_TMP/current.zorn"

# Both independently underivable nested conversions must be present in the generated fix.
nested_edit=$E2E_TMP/nested-edit.zorn
nested_skeleton=$E2E_TMP/nested-skeleton.zorn
sed -e 's/^    reading: i64,/    reading: i32,/' -e 's/^    code: i64,/    code: u32,/' \
    -e 's/reading: 41/reading: 141/' -e 's/code: 23/code: 123/' \
    "$E2E_TMP/current.zorn" > "$nested_edit"
remember_live
zr apply "$first" "$nested_edit" --base "#$nested_base"
assert_exit 1
assert_field "$ZORN_OUT" error.code E_MIGRATE_UNDERIVABLE
migration_fix E_MIGRATE_UNDERIVABLE "$nested_skeleton"
zr apply "$first" "$nested_edit" --base "#$nested_base" --migrate "$nested_skeleton"
assert_exit 1
assert_field "$ZORN_OUT" error.code E_MISSING_FIELD
assert_unchanged 'failed nested migration check'
sed -e 's/return Meter {/return Meter { reading: cast<i32>(old.reading),/' \
    -e 's/return Tag {/return Tag { code: cast<u32>(old.code),/' \
    "$nested_skeleton" > "$E2E_TMP/nested-fix.zorn"
zr apply "$first" "$nested_edit" --base "#$nested_base" --migrate "$E2E_TMP/nested-fix.zorn" --probation-ticks 0
assert_exit 0
assert_field "$ZORN_OUT" result.migrated true
assert_conversion CounterState derived-struct
assert_conversion Meter user
assert_conversion Tag user
assert_state "$first" meter.reading 41
assert_state "$first" meter.valid true
assert_state "$first" tag.code 23
assert_state "$first" tag.rank 7
zr tick "$first" 1
assert_exit 0
assert_state "$first" count 16

e2e_stop "$first"
e2e_assert_clean
