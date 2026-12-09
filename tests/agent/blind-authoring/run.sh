#!/bin/sh
# Blind authoring check: one fresh, isolated Claude Code session (claude-haiku-5-5, effort low)
# gets exactly `i want a basic window but with sdl3 and sdl3-gpu in zorn` and an installed Zorn
# toolchain; the harness then records what it did and whether a real SDL3 GPU frame appeared.
#
#   sh tests/agent/blind-authoring/run.sh [--checkout DIR | --prefix DIR] [--out DIR]
#       [--timeout-min N] [--display headless|host|none] [--keep] [--preflight-only]
#
# See README.md in this directory.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
exec python3 -IB "$here/blind_authoring.py" "$@"
