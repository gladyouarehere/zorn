#!/bin/sh
# Build twice against one versioned library; distribute only the packages (§10.6.9).
: "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}"
. "$E2E_LIB/common.sh"
e2e_init
root=$(cd "$E2E_LIB/../../.." && pwd)
case $ZORN in /*) ;; *) ZORN=$(pwd)/$ZORN ;; esac
src=$E2E_TMP/author
prefix=$E2E_TMP/recipient
mkdir -p "$src/shared" "$src/one" "$src/two" "$E2E_TMP/home" || e2e_fail mkdir
printf 'pub fn enough(n: u64) -> bool { return n >= 2; }\n' >"$src/shared/shared.zorn"
version() {
    printf '{"format":"zorn.project/v3","name":"shared","version":"%s","sources":["shared.zorn"]}\n' "$1" >"$src/shared/lib.zornproj"
}
version 1.4.0
for app in one two; do
    printf '%s\n' '{"format":"zorn.project/v3","libraries":["../shared/lib.zornproj"],"requires":[{"name":"shared","version":"1.3.2"}],"sources":["main.zorn"]}' >"$src/$app/app.zornproj"
    printf 'import shared;\nif shared::enough(2) { println("%s"); }\n' "$app" >"$src/$app/main.zorn"
    zr package "$src/$app/app.zornproj" -o "$E2E_TMP/$app.zornpkg"
    assert_exit 0
    assert_field "$ZORN_OUT" result.libraries.0.version 1.4.0
    assert_field "$ZORN_OUT" result.inputs 4
    printf '%s' "$ZORN_OUT" >"$E2E_TMP/$app.json"
done
mkdir -p "$src/live" || e2e_fail mkdir
printf '%s\n' '{"format":"zorn.project/v3","sources":["main.zorn"]}' >"$src/live/app.zornproj"
cat >"$src/live/main.zorn" <<'ZORN'
struct State { count: i64, }
cell live { state: State; caps: []; }
fn live.init() -> State { return State { count: 0 }; }
fn live.step(inout s: State, dt: f64) -> void { s.count += 1; }
ZORN
zr package "$src/live/app.zornproj" -o "$E2E_TMP/live.zornpkg"
assert_exit 0
version 2.0.0
zr package "$src/one/app.zornproj" -o "$E2E_TMP/refused"
assert_exit 2
assert_field "$ZORN_OUT" error.code E_LIBRARY_VERSION
assert_field "$ZORN_OUT" error.details.required 1.3.2
assert_field "$ZORN_OUT" error.details.found 2.0.0
[ ! -e "$E2E_TMP/refused" ] || e2e_fail 'version refusal created output'
rm -r "$src" || e2e_fail 'could not remove authoring fixture'

# Install into an empty prefix. Neither the build nor the launch can consult the source fixture.
rt=${ZORN_HOST:-$root/runtime/build/zorn-host}
case $rt in /*) ;; *) rt=$root/$rt ;; esac
(cd "$root" && ZORN_CLI="$ZORN" ZORN_RUNTIME="$(dirname "$rt")" sh packaging/linux/install.sh install "$prefix") || e2e_fail install
cd "$E2E_TMP" || e2e_fail cd
hide_checkout=false
if command -v bwrap >/dev/null && bwrap --ro-bind / / --unshare-net true 2>/dev/null; then hide_checkout=true; fi
recipient() {
    set -- env -i HOME="$E2E_TMP/home" PATH="$prefix/bin:/usr/bin:/bin" TMPDIR="$E2E_TMP" ZORN_RUNTIME_DIR="$ZORN_RUNTIME_DIR" zorn "$@"
    if "$hide_checkout"; then
        bwrap --ro-bind / / --dev /dev --proc /proc --unshare-net --tmpfs "$root" --bind "$E2E_TMP" "$E2E_TMP" --chdir "$E2E_TMP" "$@"
    else
        "$@"
    fi
}

# Generate a real descriptor over 2 MiB from member entries, with over 8 MiB of
# source spread across members. Whitespace keeps the canonical artifacts small.
python3 - <<'PY' || e2e_fail 'create large project'
import json
import os
from pathlib import Path

root = Path("large-author")
root.mkdir()
sources = ["helper.zorn", "main.zorn"]
(root / sources[0]).write_bytes(b"fn count(n: u64) -> u64 { return n; }\n".ljust(4 * 1024**2, b" "))
(root / sources[1]).write_bytes(b'if count(2) == 2 { println("large"); }\n'.ljust(4 * 1024**2 + 1, b" "))
empty = root / "empty.zorn"
empty.touch()
sources.append(empty.name)
for i in range(30_000):
    name = f"empty{i}.zorn"
    os.link(empty, root / name)
    sources.append(name)
(root / "app.zornproj").write_text(json.dumps({"format": "zorn.project/v1", "sources": sources}))
(root / "unlisted.bin").write_bytes(b"outside the project")
PY
local_build=$(recipient --json build large-author/app.zornproj -o large.local) || e2e_fail "large local build: $local_build"
large_package=$(recipient --json package large-author/app.zornproj -o large.zornpkg) || e2e_fail "large package: $large_package"
assert_field "$large_package" result.inputs 30004
python3 - <<'PY' || e2e_fail 'verify large package inputs'
from hashlib import sha256
import json
from pathlib import Path

checkout = Path("large-author")
package = Path("large.zornpkg")
manifest = (checkout / "app.zornproj").read_bytes()
assert len(manifest) > 65_536
sources = json.loads(manifest)["sources"]
descriptor = (package / "package.json").read_bytes()
assert len(descriptor) > 2 * 1024**2
unit, = json.loads(descriptor)["units"]
members = [(checkout / name).read_bytes() for name in sources]
assert sum(map(len, members)) > 8 * 1024**2
assert unit["manifest"] == sha256(manifest).hexdigest()
assert unit["members"] == [sha256(data).hexdigest() for data in members]
assert {path.name for path in (package / "inputs").iterdir()} == {unit["manifest"], *unit["members"]}
for data in [manifest, *members[:3]]:
    assert (package / "inputs" / sha256(data).hexdigest()).read_bytes() == data
PY

# Exhaust a file-size budget while recording a blob and while rebuilding over an
# existing bundle. Neither operation may publish its incomplete staging tree.
python3 - "$prefix/bin/zorn" <<'PY' || e2e_fail 'write failure changed a destination'
import json
from pathlib import Path
import resource
import signal
import subprocess
import sys

def check_limit(limit, *args):
    def file_limit():
        signal.signal(signal.SIGXFSZ, signal.SIG_IGN)
        resource.setrlimit(resource.RLIMIT_FSIZE, (limit, limit))

    result = subprocess.run(
        [sys.argv[1], "--json", *args], capture_output=True,
        preexec_fn=file_limit, restore_signals=False,
    )
    assert result.returncode == 3, (result.stdout, result.stderr)
    error = json.loads(result.stdout)["error"]
    assert error["code"] == "E_INPUT_RESOURCE" and error["details"]["kind"] == "scratch_space", error
    assert not list(Path(".").glob("zorn-package-*"))

check_limit(1024**2, "package", "large-author/app.zornproj", "-o", "limited.zornpkg")
assert not Path("limited.zornpkg").exists()
destination = Path("large.local")
before = {path.name: path.read_bytes() for path in destination.iterdir()}
check_limit(1024, "build", "large.zornpkg", "-o", str(destination))
assert {path.name: path.read_bytes() for path in destination.iterdir()} == before
PY
rm -r large-author || e2e_fail 'could not remove large authoring fixture'
large_rebuilt=$(recipient --json build large.zornpkg -o large.rebuilt) || e2e_fail "large offline rebuild: $large_rebuilt"
for hash in ir_hash bundle_hash; do
    expected=$(json_field "$local_build" "result.$hash")
    assert_field "$large_package" "result.$hash" "$expected"
    assert_field "$large_rebuilt" "result.$hash" "$expected"
done
for artifact in source.zorn ir.json generated.c; do
    cmp "large.local/$artifact" "large.zornpkg/$artifact" || e2e_fail "packaged $artifact changed"
    cmp "large.local/$artifact" "large.rebuilt/$artifact" || e2e_fail "offline $artifact changed"
done
for target in large.local large.zornpkg large.rebuilt; do
    result=$(recipient --json run "$target" 2>out) || e2e_fail "launch $target: $result"
    assert_field "$result" result.exit_status 0
    printf 'large\n' | cmp - out || e2e_fail "wrong output from $target"
done

for app in one two; do
    pkg=$app.zornpkg
    built=$(recipient --json build "$pkg" -o "$app.rebuilt") || e2e_fail "offline build: $built"
    original=$(cat "$app.json")
    for hash in ir_hash bundle_hash; do
        assert_field "$built" "result.$hash" "$(json_field "$original" "result.$hash")"
    done
    for artifact in "$pkg" "$app.rebuilt"; do
        result=$(recipient --json run "$artifact" 2>out) || e2e_fail "launch $artifact: $result"
        assert_field "$result" result.host "$prefix/bin/zorn-host"
        assert_field "$result" result.exit_status 0
        printf '%s\n' "$app" | cmp - out || e2e_fail "wrong output from $artifact"
    done
done
for app in one two; do
    python3 - "$app.zornpkg" <<'PY' || e2e_fail 'package binary digest'
import hashlib, json, pathlib, sys
root = pathlib.Path(sys.argv[1])
package = json.loads((root / "package.json").read_text())
manifest = json.loads((root / "manifest.json").read_text())
assert package["format"] == "zorn.package/v2"
assert package["binary_hash"] == hashlib.sha256((root / manifest["binary"]).read_bytes()).hexdigest()
PY
done
# A package launch validates recorded inputs without requiring a native compiler.
CC=/no-such-compiler zr run one.zornpkg
assert_exit 0
assert_field "$ZORN_OUT" result.run_once true
[ "$ZORN_ERR" = one ] || e2e_fail 'package launch did not run the recorded program'

# A different, still loadable shared object must not run under the original package metadata.
one_binary=$(python3 -c 'import json; print(json.load(open("one.zornpkg/manifest.json"))["binary"])') || e2e_fail manifest
two_binary=$(python3 -c 'import json; print(json.load(open("two.zornpkg/manifest.json"))["binary"])') || e2e_fail manifest
cp -R one.zornpkg changed-binary.zornpkg || e2e_fail copy
cp "two.zornpkg/$two_binary" "changed-binary.zornpkg/$one_binary" || e2e_fail copy
zr run changed-binary.zornpkg
assert_exit 3
assert_field "$ZORN_OUT" error.code E_PACKAGE
assert_field "$ZORN_OUT" error.details.reason hash
assert_field "$ZORN_OUT" error.details.field binary_hash
zr build changed-binary.zornpkg -o changed-binary.rebuilt
assert_exit 0

# Legacy v1 packages can rebuild and run without trusting their unchecked native binary.
cp -R changed-binary.zornpkg legacy.zornpkg || e2e_fail copy
python3 - <<'PY' || e2e_fail 'make legacy package'
import json
from pathlib import Path
path = Path("legacy.zornpkg/package.json")
package = json.loads(path.read_text())
package["format"] = "zorn.package/v1"
del package["binary_hash"]
path.write_text(json.dumps(package))
PY
zr build legacy.zornpkg -o legacy.rebuilt
assert_exit 0
zr run legacy.zornpkg
assert_exit 0
[ "$ZORN_ERR" = one ] || e2e_fail 'legacy launch used its unchecked binary'

# The host gets the verified private copy even if the package changes just before host startup.
cp -R one.zornpkg raced.zornpkg || e2e_fail copy
cat >"$E2E_TMP/race-host" <<'SH'
#!/bin/sh
printf changed >>"$SOURCE_BINARY"
exec "$REAL_HOST" "$@"
SH
chmod +x "$E2E_TMP/race-host" || e2e_fail chmod
ZORN_HOST="$E2E_TMP/race-host" REAL_HOST="$rt" SOURCE_BINARY="$E2E_TMP/raced.zornpkg/$one_binary" zr run raced.zornpkg
assert_exit 0
[ "$ZORN_ERR" = one ] || e2e_fail 'launch did not use the verified copy'
zr run raced.zornpkg
assert_exit 3
assert_field "$ZORN_OUT" error.details.field binary_hash

# Missing, null and malformed v2 digests are never treated as legacy packages.
for kind in missing null malformed uppercase; do
    cp -R one.zornpkg "bad-binary-$kind.zornpkg" || e2e_fail copy
    python3 - "bad-binary-$kind.zornpkg/package.json" "$kind" <<'PY' || e2e_fail 'change binary digest'
import json, sys
from pathlib import Path
path = Path(sys.argv[1])
package = json.loads(path.read_text())
kind = sys.argv[2]
if kind == "missing":
    del package["binary_hash"]
elif kind == "null":
    package["binary_hash"] = None
elif kind == "malformed":
    package["binary_hash"] = "abc"
else:
    package["binary_hash"] = "A" * 64
path.write_text(json.dumps(package))
PY
    zr run "bad-binary-$kind.zornpkg"
    assert_exit 3
    assert_field "$ZORN_OUT" error.code E_PACKAGE
    case $kind in missing|null) reason=schema ;; *) reason=input ;; esac
    assert_field "$ZORN_OUT" error.details.reason "$reason"
done

cp -R one.zornpkg linked-binary.zornpkg || e2e_fail copy
rm "linked-binary.zornpkg/$one_binary" || e2e_fail remove
ln -s "../one.zornpkg/$one_binary" "linked-binary.zornpkg/$one_binary" || e2e_fail symlink
zr run linked-binary.zornpkg
assert_exit 3
assert_field "$ZORN_OUT" error.code E_PACKAGE
assert_field "$ZORN_OUT" error.details.reason hash

# Both formats can start a persistent cell after the launcher removes its private scratch.
for format in v2 v1; do
    cp -R live.zornpkg "live-$format.zornpkg" || e2e_fail copy
    if [ "$format" = v1 ]; then
        python3 - <<'PY' || e2e_fail 'make legacy live package'
import json
from pathlib import Path
path = Path("live-v1.zornpkg/package.json")
package = json.loads(path.read_text())
package["format"] = "zorn.package/v1"
del package["binary_hash"]
path.write_text(json.dumps(package))
PY
    fi
    zr run "live-$format.zornpkg" --paused --detach
    assert_exit 0
    id=$(json_field "$ZORN_OUT" result.id) || e2e_fail 'live package id'
    zr tick "$id" 2
    assert_exit 0
    zr state "$id" --path count
    assert_exit 0
    assert_field "$ZORN_OUT" result.value 2
    zr stop "$id"
    assert_exit 0
done

# Neither a rebuild nor a launch may use metadata that disagrees with the program or bundle.
for field in ir_hash bundle_hash; do
    bad="bad-$field.zornpkg"
    cp -R one.zornpkg "$bad" || e2e_fail copy
    python3 - "$bad/package.json" "$field" <<'PY' || e2e_fail 'change package hash'
import json, sys
path, field = sys.argv[1:]
with open(path) as f:
    package = json.load(f)
package[field] = "0" * 64
with open(path, "w") as f:
    json.dump(package, f)
PY
    zr build "$bad" -o "$bad.rebuilt"
    assert_exit 3
    assert_field "$ZORN_OUT" error.code E_PACKAGE
    assert_field "$ZORN_OUT" error.details.reason hash
    assert_field "$ZORN_OUT" error.details.field "$field"
    [ ! -e "$bad.rebuilt" ] || e2e_fail 'invalid hashes produced a bundle'
    zr run "$bad"
    assert_exit 3
    assert_field "$ZORN_OUT" error.code E_PACKAGE
    assert_field "$ZORN_OUT" error.details.field "$field"
done

# Matching forged metadata must still disagree with the actual same-toolchain rebuild.
cp -R one.zornpkg forged-bundle.zornpkg || e2e_fail copy
python3 - <<'PY' || e2e_fail 'forge bundle hash'
import json
from pathlib import Path
for name in ("package.json", "manifest.json"):
    path = Path("forged-bundle.zornpkg") / name
    obj = json.loads(path.read_text())
    obj["bundle_hash"] = "0" * 64
    path.write_text(json.dumps(obj))
PY
zr build forged-bundle.zornpkg -o forged-bundle.rebuilt
assert_exit 3
assert_field "$ZORN_OUT" error.details.field bundle_hash
[ ! -e forged-bundle.rebuilt ] || e2e_fail 'mismatched rebuild produced a bundle'

# Failed rebuilds must not replace an existing bundle.
cp one.rebuilt/manifest.json preserved.json || e2e_fail copy
zr build forged-bundle.zornpkg -o one.rebuilt
assert_exit 3
cmp preserved.json one.rebuilt/manifest.json || e2e_fail 'failed rebuild replaced its destination'

# The quota includes package.json before accounting for any recorded file.
limit=$(wc -c <one.zornpkg/package.json | tr -d ' ')
ZORN_PROJECT_INPUT_BYTES=$limit zr build one.zornpkg -o one.rebuilt
assert_exit 3
assert_field "$ZORN_OUT" error.code E_INPUT_RESOURCE
assert_field "$ZORN_OUT" error.details.reason quota
assert_field "$ZORN_OUT" error.details.limit "$limit"
assert_field "$ZORN_OUT" error.details.observed "$((limit + 1))"
assert_field "$ZORN_OUT" error.details.index 0
cmp preserved.json one.rebuilt/manifest.json || e2e_fail 'quota failure replaced its destination'

# Refuse an inconsistent descriptor before changing the destination.
for problem in truncated member-count index-range index-overflow; do
    bad="bad-$problem.zornpkg"
    cp -R one.zornpkg "$bad" || e2e_fail copy
    python3 - "$bad/package.json" "$problem" <<'PY' || e2e_fail 'damage package descriptor'
import json
from pathlib import Path
import sys

path, problem = Path(sys.argv[1]), sys.argv[2]
if problem == "truncated":
    path.write_bytes(path.read_bytes()[:-1])
else:
    package = json.loads(path.read_bytes())
    unit = package["units"][0]
    if problem == "member-count":
        unit["members"].pop()
    else:
        unit["libraries"][0] = 2 if problem == "index-range" else 2**100
    path.write_text(json.dumps(package))
PY
    zr build "$bad" -o one.rebuilt
    assert_exit 3
    case "$problem" in
        truncated) assert_field "$ZORN_OUT" error.details.reason schema ;;
        index-overflow)
            assert_field "$ZORN_OUT" error.code E_INPUT_RESOURCE
            assert_field "$ZORN_OUT" error.details.reason representation
            assert_field "$ZORN_OUT" error.details.kind package_unit_index
            assert_field "$ZORN_OUT" error.details.index 0 ;;
        *) assert_field "$ZORN_OUT" error.details.reason graph ;;
    esac
    cmp preserved.json one.rebuilt/manifest.json || e2e_fail 'invalid descriptor replaced its destination'
done

# A changed source with a recomputed input digest is still a different program.
cp -R one.zornpkg changed-source.zornpkg || e2e_fail copy
python3 - <<'PY' || e2e_fail 'change recorded source'
import hashlib, json
from pathlib import Path
root = Path("changed-source.zornpkg")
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
zr build changed-source.zornpkg -o changed-source.rebuilt
assert_exit 3
assert_field "$ZORN_OUT" error.details.field ir_hash
[ ! -e changed-source.rebuilt ] || e2e_fail 'changed program produced a bundle'
zr run changed-source.zornpkg
assert_exit 3
assert_field "$ZORN_OUT" error.details.field ir_hash

# A different recorded toolchain may rebuild to different generated C.
cp -R one.zornpkg other-toolchain.zornpkg || e2e_fail copy
python3 - <<'PY' || e2e_fail 'change recorded toolchain'
import hashlib, json
from pathlib import Path
root = Path("other-toolchain.zornpkg")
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
zr build other-toolchain.zornpkg -o other-toolchain.rebuilt
assert_exit 0
assert_field "$ZORN_OUT" result.ir_hash "$(json_field "$(cat one.json)" result.ir_hash)"

# Check the stored bundle metadata and generated C before starting its binary.
cp -R one.zornpkg changed-manifest.zornpkg || e2e_fail copy
python3 - <<'PY' || e2e_fail 'change bundle manifest'
import json
from pathlib import Path
path = Path("changed-manifest.zornpkg/manifest.json")
manifest = json.loads(path.read_text())
manifest["ir_hash"] = "0" * 64
path.write_text(json.dumps(manifest))
PY
zr run changed-manifest.zornpkg
assert_exit 3
assert_field "$ZORN_OUT" error.details.field ir_hash
cp -R one.zornpkg changed-c.zornpkg || e2e_fail copy
printf '\nchanged\n' >>changed-c.zornpkg/generated.c
zr run changed-c.zornpkg
assert_exit 3
assert_field "$ZORN_OUT" error.details.field bundle_hash

# run_once is checked against the program, not trusted as an instruction to detach.
cp -R one.zornpkg changed-mode.zornpkg || e2e_fail copy
python3 - <<'PY' || e2e_fail 'change run mode'
import json
from pathlib import Path
path = Path("changed-mode.zornpkg/package.json")
package = json.loads(path.read_text())
package["run_once"] = False
path.write_text(json.dumps(package))
PY
zr run changed-mode.zornpkg --detach
assert_exit 3
assert_field "$ZORN_OUT" error.code E_PACKAGE
assert_field "$ZORN_OUT" error.details.reason schema
zr build changed-mode.zornpkg -o changed-mode.rebuilt
assert_exit 3
assert_field "$ZORN_OUT" error.code E_PACKAGE

zr run one.zornpkg --detach
assert_exit 2
assert_field "$ZORN_OUT" error.details.run_once true
ln -s one.zornpkg alias || e2e_fail symlink
zr build one.zornpkg -o alias
assert_exit 2
assert_field "$ZORN_OUT" error.code E_USAGE

blob=$(python3 -c 'import json; print(json.load(open("one.zornpkg/package.json"))["units"][1]["members"][0])') || e2e_fail lock
mkdir hardlink-dest || e2e_fail mkdir
ln "one.zornpkg/inputs/$blob" hardlink-dest/generated.c || e2e_fail hardlink
zr build one.zornpkg -o hardlink-dest
assert_exit 3
assert_field "$ZORN_OUT" error.code E_IO
[ "one.zornpkg/inputs/$blob" -ef hardlink-dest/generated.c ] || e2e_fail 'rebuild replaced its input alias'

# Package reads must reject symlinks even when the target has the right bytes.
for component in package.json inputs "inputs/$blob"; do
    cp -R one.zornpkg linked.zornpkg || e2e_fail copy
    rm -r "linked.zornpkg/$component" || e2e_fail remove
    ln -s "$E2E_TMP/one.zornpkg/$component" "linked.zornpkg/$component" || e2e_fail symlink
    zr build linked.zornpkg -o linked.rebuilt
    assert_exit 3
    assert_field "$ZORN_OUT" error.code E_PACKAGE
    [ ! -e linked.rebuilt ] || e2e_fail 'linked input produced a bundle'
    rm -r linked.zornpkg || e2e_fail remove
done

# Test failure at the publication boundary after a successful native build.
# A directory at an artifact path used to leave a mix of old and new artifacts.
cp -R one.rebuilt obstructed || e2e_fail copy
rm obstructed/ir.json || e2e_fail remove
mkdir obstructed/ir.json || e2e_fail mkdir
zr build two.zornpkg -o obstructed
assert_exit 3
cmp one.rebuilt/generated.c obstructed/generated.c || e2e_fail 'failed publication changed generated C'
cmp preserved.json obstructed/manifest.json || e2e_fail 'failed publication replaced the manifest'

# A successful replacement updates the bundle and preserves unrelated entries.
mkdir one.rebuilt/user || e2e_fail mkdir
printf 'keep\n' >one.rebuilt/user/note
zr build two.zornpkg -o one.rebuilt
assert_exit 0
assert_field "$ZORN_OUT" result.ir_hash "$(json_field "$(cat two.json)" result.ir_hash)"
printf 'keep\n' | cmp - one.rebuilt/user/note || e2e_fail 'rebuild deleted an unrelated file'
zr run one.rebuilt
assert_exit 0
[ "$ZORN_ERR" = two ] || e2e_fail 'replacement bundle ran the wrong program'

printf 'changed' >"one.zornpkg/inputs/$blob"
zr build one.zornpkg -o damaged
assert_exit 3
assert_field "$ZORN_OUT" error.code E_PACKAGE
assert_field "$ZORN_OUT" error.details.reason hash
[ ! -e damaged ] || e2e_fail 'damaged input produced a bundle'
zr run one.zornpkg
assert_exit 3
assert_field "$ZORN_OUT" error.code E_PACKAGE
assert_field "$ZORN_OUT" error.details.reason hash
echo 'PASS package: large offline rebuild, clean-prefix execution, input integrity and atomic output'
