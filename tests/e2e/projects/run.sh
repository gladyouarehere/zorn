#!/bin/sh
# Multi-file project suite (DESIGN.md §10.1): the work queue of examples/work-queue, built from
# its .zornproj and from the hand-written single-file oracle tests/projects/work_queue/expected.zorn,
# through the real zorn CLI and zorn-host. The scenarios are in projects.py:
#
#   oracle_hashes      pinned oracle hashes; `pack` (text and JSON) reproduces expected.zorn
#   artifact_parity    canonical IR, hashes, generated C, source and bundle_hash equal for both
#                      inputs; `build queue.zornproj` writes queue.zornbundle next to the manifest
#   entry_parity       a project-built and a single-file cell give the oracle's entry results
#   live_edit          the documented member edit, applied with `apply <id> queue.zornproj --base`:
#                      same process, new behavior, queued jobs kept; stale base refused
#   trap_site          a trap in the project-built cell reports the canonical-source site
#   migration_restart  capacity 4 -> 8 with an explicit --migrate file on a --store cell, then
#                      checkpoint, kill -9 and --restore: migrated queue and head preserved
#   stale_base         a project edit against an old base leaves head, state and journal alone
#   malformed_member   an unknown name in one member: authored span (member path, byte offsets,
#                      Unicode line/col), no packed text, the running cell untouched
#
# Every host runs in this suite's private runtime directory and is stopped by common.sh's exit
# trap. Inputs are copied into the temporary directory; the suite checks they are unchanged.
here=$(cd "$(dirname "$0")" && pwd -P) || exit 1
root=$(cd "$here/../../.." && pwd -P) || exit 1
: "${ZORN:=$root/compiler/target/debug/zorn}"
: "${ZORN_HOST:=$root/runtime/build/zorn-host}"
case $ZORN in /*) ;; *) ZORN=$PWD/$ZORN ;; esac
case $ZORN_HOST in /*) ;; *) ZORN_HOST=$PWD/$ZORN_HOST ;; esac
: "${E2E_LIB:=$here/../lib}"
export ZORN ZORN_HOST
cd "$here" || exit 1
. "$E2E_LIB/common.sh"
e2e_init
python3 -IB ./projects.py
