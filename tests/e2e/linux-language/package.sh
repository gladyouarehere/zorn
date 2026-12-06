#!/bin/sh
# Build twice against one versioned library; distribute only the packages (§10.6.9).
: "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}"
. "$E2E_LIB/common.sh"
e2e_init
root=$(cd "$E2E_LIB/../../.." && pwd)
case $AGENTLANG in /*) ;; *) AGENTLANG=$(pwd)/$AGENTLANG ;; esac
src=$E2E_TMP/author
prefix=$E2E_TMP/recipient
mkdir -p "$src/shared" "$src/one" "$src/two" "$E2E_TMP/home" || e2e_fail mkdir
printf 'pub fn enough(n: u64) -> bool { return n >= 2; }\n' >"$src/shared/shared.al"
version() {
    printf '{"format":"agentlang.project/v3","name":"shared","version":"%s","sources":["shared.al"]}\n' "$1" >"$src/shared/lib.alproj"
}
version 1.4.0
for app in one two; do
    printf '%s\n' '{"format":"agentlang.project/v3","libraries":["../shared/lib.alproj"],"requires":[{"name":"shared","version":"1.3.2"}],"sources":["main.al"]}' >"$src/$app/app.alproj"
    printf 'import shared;\nif shared::enough(2) { println("%s"); }\n' "$app" >"$src/$app/main.al"
    al package "$src/$app/app.alproj" -o "$E2E_TMP/$app.alpkg"
    assert_exit 0
    assert_field "$AL_OUT" result.libraries.0.version 1.4.0
    assert_field "$AL_OUT" result.inputs 4
    printf '%s' "$AL_OUT" >"$E2E_TMP/$app.json"
done
version 2.0.0
al package "$src/one/app.alproj" -o "$E2E_TMP/refused"
assert_exit 2
assert_field "$AL_OUT" error.code E_LIBRARY_VERSION
assert_field "$AL_OUT" error.details.required 1.3.2
assert_field "$AL_OUT" error.details.found 2.0.0
[ ! -e "$E2E_TMP/refused" ] || e2e_fail 'version refusal created output'
rm -r "$src" || e2e_fail 'could not remove authoring fixture'

# Install into an empty prefix. Neither the build nor the launch can consult the source fixture.
rt=${AGENTLANG_HOST:-$root/runtime/build/agentlang-host}
(cd "$root" && AL_CLI="$AGENTLANG" AL_RUNTIME="$(dirname "$rt")" sh packaging/linux/install.sh install "$prefix") || e2e_fail install
cd "$E2E_TMP" || e2e_fail cd
hide_checkout=false
if command -v bwrap >/dev/null && bwrap --ro-bind / / --unshare-net true 2>/dev/null; then hide_checkout=true; fi
recipient() {
    set -- env -i HOME="$E2E_TMP/home" PATH="$prefix/bin:/usr/bin:/bin" TMPDIR="$E2E_TMP" AGENTLANG_RUNTIME_DIR="$AGENTLANG_RUNTIME_DIR" agentlang "$@"
    if "$hide_checkout"; then
        bwrap --ro-bind / / --dev /dev --proc /proc --unshare-net --tmpfs "$root" --bind "$E2E_TMP" "$E2E_TMP" --chdir "$E2E_TMP" "$@"
    else
        "$@"
    fi
}
for app in one two; do
    pkg=$app.alpkg
    built=$(recipient --json build "$pkg" -o "$app.rebuilt") || e2e_fail "offline build: $built"
    original=$(cat "$app.json")
    for hash in ir_hash bundle_hash; do
        assert_field "$built" "result.$hash" "$(json_field "$original" "result.$hash")"
    done
    for artifact in "$pkg" "$app.rebuilt"; do
        result=$(recipient --json run "$artifact" 2>out) || e2e_fail "launch $artifact: $result"
        assert_field "$result" result.host "$prefix/bin/agentlang-host"
        assert_field "$result" result.exit_status 0
        printf '%s\n' "$app" | cmp - out || e2e_fail "wrong output from $artifact"
    done
done
# A package launch validates recorded inputs without requiring a native compiler.
CC=/no-such-compiler al run one.alpkg
assert_exit 0
assert_field "$AL_OUT" result.run_once true
[ "$AL_ERR" = one ] || e2e_fail 'package launch did not run the recorded program'

# Neither a rebuild nor a launch may use metadata that disagrees with the program or bundle.
for field in ir_hash bundle_hash; do
    bad="bad-$field.alpkg"
    cp -R one.alpkg "$bad" || e2e_fail copy
    python3 - "$bad/package.json" "$field" <<'PY' || e2e_fail 'change package hash'
import json, sys
path, field = sys.argv[1:]
with open(path) as f:
    package = json.load(f)
package[field] = "0" * 64
with open(path, "w") as f:
    json.dump(package, f)
PY
    al build "$bad" -o "$bad.rebuilt"
    assert_exit 3
    assert_field "$AL_OUT" error.code E_PACKAGE
    assert_field "$AL_OUT" error.details.reason hash
    assert_field "$AL_OUT" error.details.field "$field"
    [ ! -e "$bad.rebuilt" ] || e2e_fail 'invalid hashes produced a bundle'
    al run "$bad"
    assert_exit 3
    assert_field "$AL_OUT" error.code E_PACKAGE
    assert_field "$AL_OUT" error.details.field "$field"
done

# Matching forged metadata must still disagree with the actual same-toolchain rebuild.
cp -R one.alpkg forged-bundle.alpkg || e2e_fail copy
python3 - <<'PY' || e2e_fail 'forge bundle hash'
import json
from pathlib import Path
for name in ("package.json", "manifest.json"):
    path = Path("forged-bundle.alpkg") / name
    obj = json.loads(path.read_text())
    obj["bundle_hash"] = "0" * 64
    path.write_text(json.dumps(obj))
PY
al build forged-bundle.alpkg -o forged-bundle.rebuilt
assert_exit 3
assert_field "$AL_OUT" error.details.field bundle_hash
[ ! -e forged-bundle.rebuilt ] || e2e_fail 'mismatched rebuild produced a bundle'

# Failed rebuilds must not replace an existing bundle.
cp one.rebuilt/manifest.json preserved.json || e2e_fail copy
al build forged-bundle.alpkg -o one.rebuilt
assert_exit 3
cmp preserved.json one.rebuilt/manifest.json || e2e_fail 'failed rebuild replaced its destination'

# A changed source with a recomputed input digest is still a different program.
cp -R one.alpkg changed-source.alpkg || e2e_fail copy
python3 - <<'PY' || e2e_fail 'change recorded source'
import hashlib, json
from pathlib import Path
root = Path("changed-source.alpkg")
path = root / "package.json"
package = json.loads(path.read_text())
old = (root / "inputs" / package["units"][1]["members"][0]).read_bytes()
new = old.replace(b">= 2", b">= 3")
assert new != old
digest = hashlib.sha256(new).hexdigest()
(root / "inputs" / digest).write_bytes(new)
package["units"][1]["members"][0] = digest
path.write_text(json.dumps(package))
PY
al build changed-source.alpkg -o changed-source.rebuilt
assert_exit 3
assert_field "$AL_OUT" error.details.field ir_hash
[ ! -e changed-source.rebuilt ] || e2e_fail 'changed program produced a bundle'
al run changed-source.alpkg
assert_exit 3
assert_field "$AL_OUT" error.details.field ir_hash

# A different recorded toolchain may rebuild to different generated C.
cp -R one.alpkg other-toolchain.alpkg || e2e_fail copy
python3 - <<'PY' || e2e_fail 'change recorded toolchain'
import hashlib, json
from pathlib import Path
root = Path("other-toolchain.alpkg")
source = root / "generated.c"
source.write_bytes(source.read_bytes() + b"\n/* another toolchain */\n")
digest = hashlib.sha256(source.read_bytes()).hexdigest()
for name in ("package.json", "manifest.json"):
    path = root / name
    obj = json.loads(path.read_text())
    obj["bundle_hash"] = digest
    if name == "manifest.json":
        obj["compiler_version"] = "other"
    path.write_text(json.dumps(obj))
PY
al build other-toolchain.alpkg -o other-toolchain.rebuilt
assert_exit 0
assert_field "$AL_OUT" result.ir_hash "$(json_field "$(cat one.json)" result.ir_hash)"

# Check the stored bundle metadata and generated C before starting its binary.
cp -R one.alpkg changed-manifest.alpkg || e2e_fail copy
python3 - <<'PY' || e2e_fail 'change bundle manifest'
import json
from pathlib import Path
path = Path("changed-manifest.alpkg/manifest.json")
manifest = json.loads(path.read_text())
manifest["ir_hash"] = "0" * 64
path.write_text(json.dumps(manifest))
PY
al run changed-manifest.alpkg
assert_exit 3
assert_field "$AL_OUT" error.details.field ir_hash
cp -R one.alpkg changed-c.alpkg || e2e_fail copy
printf '\nchanged\n' >>changed-c.alpkg/generated.c
al run changed-c.alpkg
assert_exit 3
assert_field "$AL_OUT" error.details.field bundle_hash

# run_once is checked against the program, not trusted as an instruction to detach.
cp -R one.alpkg changed-mode.alpkg || e2e_fail copy
python3 - <<'PY' || e2e_fail 'change run mode'
import json
from pathlib import Path
path = Path("changed-mode.alpkg/package.json")
package = json.loads(path.read_text())
package["run_once"] = False
path.write_text(json.dumps(package))
PY
al run changed-mode.alpkg --detach
assert_exit 3
assert_field "$AL_OUT" error.code E_PACKAGE
assert_field "$AL_OUT" error.details.reason schema
al build changed-mode.alpkg -o changed-mode.rebuilt
assert_exit 3
assert_field "$AL_OUT" error.code E_PACKAGE

al run one.alpkg --detach
assert_exit 2
assert_field "$AL_OUT" error.details.run_once true
ln -s one.alpkg alias || e2e_fail symlink
al build one.alpkg -o alias
assert_exit 2
assert_field "$AL_OUT" error.code E_USAGE
blob=$(python3 -c 'import json; print(json.load(open("one.alpkg/package.json"))["units"][1]["members"][0])') || e2e_fail lock
printf 'changed' >"one.alpkg/inputs/$blob"
al build one.alpkg -o damaged
assert_exit 3
assert_field "$AL_OUT" error.code E_PACKAGE
assert_field "$AL_OUT" error.details.reason hash
[ ! -e damaged ] || e2e_fail 'damaged input produced a bundle'
al run one.alpkg
assert_exit 3
assert_field "$AL_OUT" error.code E_PACKAGE
assert_field "$AL_OUT" error.details.reason hash
echo 'PASS package: shared dependency, version refusal, offline rebuild, clean-prefix execution and input integrity'
